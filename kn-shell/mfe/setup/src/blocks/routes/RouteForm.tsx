// `kn.route-form` (spec p2/33 R33): a `ui-routes` row's form, through the generic record API. The
// target's picker follows its kind. The rules are the server's: each refusal shows at its field.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { useApi } from '@kn/sdk/react';
import { useNavigation } from '@kn/shell-api';
import { Button, Checkbox, ErrorMessage, Field, Input, NativeSelect, useT } from '@kn/ui';
import { type FormEvent, type ReactNode, useEffect, useState } from 'react';
import { fieldErrors, type RouteDraft, routeAttributes, routeDraft, routeName, TARGET_KINDS } from './draft.ts';

interface Resource {
  readonly id: string;
  readonly attributes?: Readonly<Record<string, unknown>>;
}

/** What each picker offers. */
interface Options {
  readonly componentKeys: readonly string[];
  readonly views: readonly string[];
  readonly routes: readonly string[];
}

const NO_OPTIONS: Options = { componentKeys: [], views: [], routes: [] };
const AREAS = ['app', 'portal', 'setup'] as const;
const CHROMES = ['app', 'none', 'setup'] as const;

const names = (rows: readonly Resource[], attribute: string): string[] =>
  rows.map((row) => String(row.attributes?.[attribute] ?? '')).filter((name) => name !== '');

export function RouteForm({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const api = useApi();
  const navigation = useNavigation();
  const id = typeof props.id === 'string' && props.id !== '' ? props.id : null;
  const [draft, setDraft] = useState<RouteDraft>(routeDraft({}));
  const [etag, setEtag] = useState<string | null>(null);
  const [options, setOptions] = useState<Options>(NO_OPTIONS);
  const [errors, setErrors] = useState<Readonly<Record<string, string>>>({});
  const [failed, setFailed] = useState(false);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let live = true;
    const list = async (path: `/api/${string}`): Promise<readonly Resource[]> =>
      (await api.get<{ readonly data: readonly Resource[] }>(path, { query: { 'page[size]': '500' } })).data.data;
    void Promise.all([list('/api/components'), list('/api/ui-views'), list('/api/ui-routes')]).then(
      ([components, views, routes]) => {
        if (live) {
          setOptions({
            componentKeys: components
              .filter((row) => (row.attributes?.placements as readonly string[] | undefined)?.includes('route'))
              .map((row) => String(row.attributes?.key ?? ''))
              .filter((key) => key !== ''),
            views: names(views, 'name'),
            routes: names(routes, 'name'),
          });
        }
      },
      () => live && setFailed(true),
    );
    return () => {
      live = false;
    };
  }, [api]);

  useEffect(() => {
    if (id === null) {
      return undefined;
    }
    let live = true;
    void api.get<{ readonly data: Resource }>(`/api/ui-routes/${encodeURIComponent(id)}`).then(
      (reply) => {
        if (live) {
          setDraft(routeDraft(reply.data.data.attributes ?? {}));
          setEtag(reply.etag);
        }
      },
      () => live && setFailed(true),
    );
    return () => {
      live = false;
    };
  }, [api, id]);

  const set = (change: Partial<RouteDraft>): void => setDraft((current) => ({ ...current, ...change }));

  const submit = async (event: FormEvent): Promise<void> => {
    event.preventDefault();
    setBusy(true);
    setFailed(false);
    setErrors({});
    const attributes = routeAttributes(draft);
    try {
      if (id === null) {
        await api.post('/api/ui-routes', {
          data: { type: 'ui-routes', attributes: { ...attributes, name: routeName(draft.path) } },
        });
      } else {
        await api.patch(
          `/api/ui-routes/${encodeURIComponent(id)}`,
          { data: { type: 'ui-routes', id, attributes } },
          etag === null ? {} : { ifMatch: etag },
        );
      }
      navigation.navigate(String(props.listRoute));
    } catch (error) {
      const fields = fieldErrors(error);
      setErrors(fields);
      setFailed(Object.keys(fields).length === 0);
      setBusy(false);
    }
  };

  const picker = (key: keyof Options, label: string): ReactNode => (
    <Field id="route-ref" label={label} required error={errors.target}>
      {(aria) => (
        <NativeSelect {...aria} value={draft.ref} onChange={(event) => set({ ref: event.target.value })}>
          <option value="">{t('core.routes.choose')}</option>
          {options[key].map((name) => (
            <option key={name} value={name}>
              {name}
            </option>
          ))}
        </NativeSelect>
      )}
    </Field>
  );

  return (
    <form className="grid max-w-xl gap-3" onSubmit={(event) => void submit(event)}>
      <Field id="route-path" label={t('core.routes.path')} required error={errors.path}>
        {(aria) => <Input {...aria} value={draft.path} onChange={(event) => set({ path: event.target.value })} />}
      </Field>
      <Field id="route-title" label={t('core.routes.title')} error={errors.title}>
        {(aria) => <Input {...aria} value={draft.title} onChange={(event) => set({ title: event.target.value })} />}
      </Field>
      <Field id="route-area" label={t('core.routes.area')} error={errors.area}>
        {(aria) => (
          <NativeSelect {...aria} value={draft.area} onChange={(event) => set({ area: event.target.value })}>
            {AREAS.map((area) => (
              <option key={area} value={area}>
                {area}
              </option>
            ))}
          </NativeSelect>
        )}
      </Field>
      <Field id="route-chrome" label={t('core.routes.chrome')} error={errors.chrome}>
        {(aria) => (
          <NativeSelect {...aria} value={draft.chrome} onChange={(event) => set({ chrome: event.target.value })}>
            {CHROMES.map((chrome) => (
              <option key={chrome} value={chrome}>
                {chrome}
              </option>
            ))}
          </NativeSelect>
        )}
      </Field>
      <Field id="route-kind" label={t('core.routes.kind')} required>
        {(aria) => (
          <NativeSelect
            {...aria}
            value={draft.kind}
            onChange={(event) => set({ kind: event.target.value as RouteDraft['kind'], ref: '' })}
          >
            {TARGET_KINDS.map((kind) => (
              <option key={kind} value={kind}>
                {kind}
              </option>
            ))}
          </NativeSelect>
        )}
      </Field>
      {draft.kind === 'component' ? picker('componentKeys', t('core.routes.component')) : null}
      {draft.kind === 'view' ? picker('views', t('core.routes.view')) : null}
      {draft.kind === 'redirect' ? picker('routes', t('core.routes.route')) : null}
      {draft.kind === 'external' ? (
        <>
          <Field id="route-url" label={t('core.routes.url')} required error={errors.target}>
            {(aria) => <Input {...aria} value={draft.url} onChange={(event) => set({ url: event.target.value })} />}
          </Field>
          <Field id="route-new-tab" label={t('core.routes.newTab')}>
            {(aria) => (
              <Checkbox
                {...aria}
                checked={draft.newTab}
                onCheckedChange={(checked) => set({ newTab: checked === true })}
              />
            )}
          </Field>
        </>
      ) : null}
      <Field
        id="route-permissions"
        label={t('core.routes.permissions')}
        description={t('core.routes.permissionsHint')}
        error={errors.permissions}
      >
        {(aria) => (
          <Input {...aria} value={draft.permissions} onChange={(event) => set({ permissions: event.target.value })} />
        )}
      </Field>
      <Field id="route-enabled" label={t('core.routes.enabled')} error={errors.enabled}>
        {(aria) => (
          <Checkbox
            {...aria}
            checked={draft.enabled}
            onCheckedChange={(checked) => set({ enabled: checked === true })}
          />
        )}
      </Field>
      {errors.name === undefined ? null : <ErrorMessage>{errors.name}</ErrorMessage>}
      {failed ? <ErrorMessage>{t('core.routes.saveFailed')}</ErrorMessage> : null}
      <Button type="submit" disabled={busy}>
        {t('core.routes.save')}
      </Button>
    </form>
  );
}
