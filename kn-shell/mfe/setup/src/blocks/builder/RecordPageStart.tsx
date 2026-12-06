// `kn.record-page-start` (kn-dev spec p2/35 R16, p2/34): a collection's "Record page" and "Record
// form" steps, by `slot` (`detail.page`, the default, or `form.page`). It opens the builder (the
// route `editRoute`, with `{name}`) on the view assigned to that slot of the collection for every
// profile. With none, it opens the collection's own unassigned view of that kind if an earlier start
// made one, else it creates one, unpublished, area `app`: the default record page the workspace's
// core builds of the definition (kn-dev spec ops/ui-ledger R23, `CoreRuntime.defaultRecordView`: the
// one copy every renderer opens), named `tenant.record-page.<collection>`; a form from the detail page (its assigned view, else the
// generated one), named `tenant.record-form.<collection>` (spec p2/34 Q1, "start from the detail
// page"). Opening it again never makes a second view. The builder offers the assignment after publish.
import { CoreRuntimeContext, createViewRegistry, type ViewComponentProps } from '@kn/blocks/view-runtime';
import {
  type ApiClient,
  type CollectionSchema,
  fetchCollectionDefinition,
  records,
  type ViewDefinition,
} from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { useNavigation } from '@kn/shell-api';
import { ErrorMessage, Skeleton, type Translate, useT } from '@kn/ui';
import { type ContextType, type ReactNode, useContext, useEffect, useRef, useState } from 'react';
import { COLLECTIONS, VIEWS } from '../../api.ts';
import { routeOf, text } from '../pages/props.ts';
import {
  assignedView,
  DETAIL_PAGE,
  detailPageOf,
  formFromDetail,
  type PageSlot,
  pageSlotOf,
  recordPageCollection,
  recordPageName,
} from './recordPage.ts';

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

/** The starting definition of `slot`'s view of `schema`'s collection. */
export async function startingDefinition(
  api: ApiClient,
  schema: CollectionSchema,
  slot: PageSlot,
  generated: GeneratedPage,
): Promise<ViewDefinition> {
  return slot === DETAIL_PAGE
    ? generated(schema)
    : formFromDetail(await detailPageOf(api, schema, generated), schema, versionOf);
}

const VIEW_NAME = { 'detail.page': 'core.recordPage.viewName', 'form.page': 'core.recordPage.formViewName' } as const;

/** The view the builder opens for the collection `id`'s `slot`, created when there is none. */
export async function recordPageView(
  api: ApiClient,
  id: string,
  t: Translate,
  generated: GeneratedPage,
  slot: PageSlot = DETAIL_PAGE,
): Promise<string> {
  const collection = await records(api, COLLECTIONS).get(id);
  const attributes = collection.data.attributes;
  const name = attributes.name;
  const assigned = await assignedView(api, name, slot);
  if (assigned !== null) {
    return assigned;
  }
  const views = records(api, VIEWS);
  const base = recordPageName(name, slot);
  // A view of that name that is not this collection's view of this kind belongs to someone else.
  for (const candidate of [base, `${base}-2`, `${base}-3`]) {
    const found = await views.list({ filter: { name: { eq: candidate } } });
    const [row] = found.data;
    if (row === undefined) {
      const schema = await fetchCollectionDefinition(api, name);
      const displayName = text(attributes.displayName) ?? name;
      await views.create({
        attributes: {
          name: candidate,
          displayName: t(VIEW_NAME[slot], { collection: displayName }),
          area: 'app',
          published: false,
          definition: await startingDefinition(api, schema, slot, generated),
        },
      });
      return candidate;
    }
    if (recordPageCollection(row.attributes.definition, slot) === name) {
      return candidate;
    }
  }
  throw new Error(`no free ${slot} view name for ${name}`);
}

export function RecordPageStart({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const api = useApi();
  const navigation = useNavigation();
  // The block is drawn inside a view, so the workspace's core is loaded; the step waits until it is.
  const runtime = useContext(CoreRuntimeContext);
  const id = text(props.collection) ?? '';
  const editRoute = routeOf(props.editRoute);
  const slot = pageSlotOf(props.slot);
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  // The step runs once per collection and attempt: a new translator or navigation never starts a
  // second create.
  const deps = useRef({ navigation, t });
  deps.current = { navigation, t };
  const running = useRef<{ readonly key: string; readonly view: Promise<string> } | null>(null);
  useEffect(() => {
    if (id === '' || editRoute === undefined || runtime === null || attempt < 0) {
      return;
    }
    let live = true;
    setFailed(false);
    // A remounted effect (React's strict mode) joins the step in flight instead of starting another.
    const key = `${id}:${slot}:${attempt}`;
    if (running.current?.key !== key) {
      running.current = { key, view: recordPageView(api, id, deps.current.t, corePage(runtime), slot) };
    }
    running.current.view.then(
      (name) => {
        if (live) {
          // Replace: Back from the builder returns to the collection, not to this step.
          deps.current.navigation.navigate(editRoute, { name }, { replace: true });
        }
      },
      () => {
        if (live) {
          setFailed(true);
        }
      },
    );
    return () => {
      live = false;
    };
  }, [api, id, editRoute, slot, attempt, runtime]);
  if (failed) {
    return (
      <ErrorMessage onRetry={() => setAttempt((n) => n + 1)} retryLabel={t('ui.error.retry')}>
        {t(slot === DETAIL_PAGE ? 'core.recordPage.failed' : 'core.recordPage.formFailed')}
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
