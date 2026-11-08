// `kn.record-page-start` (kn-dev spec p2/35 R16, p2/34): a collection's "Record page" step. It opens
// the builder (the route `editRoute`, with `{name}`) on the view assigned to the collection's
// `detail.page` for every profile. With none, it opens the collection's own unassigned record page
// if an earlier start made one, else it creates one from `defaultRecordView(schema)`: unpublished,
// area `app`, named `tenant.record-page.<collection>`. Opening it again never makes a second view.
// The builder offers the assignment after publish.
import { defaultRecordView } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { type ApiClient, fetchCollectionDefinition, type JsonValue, records, type ViewDefinition } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { useNavigation } from '@kn/shell-api';
import { ErrorMessage, Skeleton, type Translate, useT } from '@kn/ui';
import { type ReactNode, useEffect, useRef, useState } from 'react';
import { COLLECTIONS, VIEWS } from '../../api.ts';
import { routeOf, text } from '../pages/props.ts';
import { defaultAssignment, recordPageCollection, recordPageName } from './recordPage.ts';

/** The view the builder opens for the collection `id`, created when there is none. */
export async function recordPageView(api: ApiClient, id: string, t: Translate): Promise<string> {
  const collection = await records(api, COLLECTIONS).get(id);
  const attributes = collection.data.attributes;
  const name = attributes.name;
  const assigned = await defaultAssignment(api, name);
  if (assigned?.target?.kind === 'view' && typeof assigned.target.ref === 'string') {
    return assigned.target.ref;
  }
  const views = records(api, VIEWS);
  const base = recordPageName(name);
  // A view of that name that is not this collection's record page belongs to someone else.
  for (const candidate of [base, `${base}-2`, `${base}-3`]) {
    const found = await views.list({ filter: { name: { eq: candidate } } });
    const [row] = found.data;
    if (row === undefined) {
      const schema = await fetchCollectionDefinition(api, name);
      const displayName = text(attributes.displayName) ?? name;
      await views.create({
        attributes: {
          name: candidate,
          displayName: t('core.recordPage.viewName', { collection: displayName }),
          area: 'app',
          published: false,
          definition: defaultRecordView(schema) as unknown as NonNullable<JsonValue>,
        },
      });
      return candidate;
    }
    if (recordPageCollection(row.attributes.definition as unknown as ViewDefinition) === name) {
      return candidate;
    }
  }
  throw new Error(`no free record page name for ${name}`);
}

export function RecordPageStart({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const api = useApi();
  const navigation = useNavigation();
  const id = text(props.collection) ?? '';
  const editRoute = routeOf(props.editRoute);
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  // The step runs once per collection and attempt: a new translator or navigation never starts a
  // second create.
  const deps = useRef({ navigation, t });
  deps.current = { navigation, t };
  const running = useRef<{ readonly key: string; readonly view: Promise<string> } | null>(null);
  useEffect(() => {
    if (id === '' || editRoute === undefined || attempt < 0) {
      return;
    }
    let live = true;
    setFailed(false);
    // A remounted effect (React's strict mode) joins the step in flight instead of starting another.
    const key = `${id}:${attempt}`;
    if (running.current?.key !== key) {
      running.current = { key, view: recordPageView(api, id, deps.current.t) };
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
  }, [api, id, editRoute, attempt]);
  if (failed) {
    return (
      <ErrorMessage onRetry={() => setAttempt((n) => n + 1)} retryLabel={t('ui.error.retry')}>
        {t('core.recordPage.failed')}
      </ErrorMessage>
    );
  }
  return (
    <div className="grid gap-2" aria-busy="true">
      <p className="text-sm text-muted-fg">{t('core.recordPage.starting')}</p>
      <Skeleton className="h-64" />
    </div>
  );
}
