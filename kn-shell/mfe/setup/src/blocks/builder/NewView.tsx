// `kn.view-new` (spec p2/35 R2; kn-dev spec p8/33 R12, R14): asks what to start from (Blank, or a
// view template and a collection), a display name and a name, and creates an unpublished view. The
// grammar is the server's: a refusal shows at the form. A failed template read leaves Blank.
import { CoreRuntimeContext, type ViewComponentProps } from '@kn/blocks/view-runtime';
import {
  fetchAllPages,
  fetchCollectionDefinition,
  isApiError,
  type JsonApiResource,
  type ViewDefinition,
} from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { useNavigation } from '@kn/shell-api';
import { Button, ErrorMessage, Field, Input, NativeSelect, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type FormEvent, type ReactNode, useContext, useMemo, useState } from 'react';
import { COLLECTIONS } from '../../api.ts';
import { routeOf } from '../pages/props.ts';
import { EMPTY_DEFINITION } from './model.ts';
import { Omissions, TemplatePicker, templateOptions, useCopy } from './TemplatePicker.tsx';
import { filledDefinition, templatesOf, type ViewTemplateFill } from './templates.ts';

export function NewView({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const copy = useCopy();
  const api = useApi();
  const navigation = useNavigation();
  const runtime = useContext(CoreRuntimeContext);
  const [displayName, setDisplayName] = useState('');
  const [name, setName] = useState('');
  const [template, setTemplate] = useState('');
  const [collection, setCollection] = useState('');
  const [failed, setFailed] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const templates = useQuery({
    queryKey: ['view-templates', 'view'],
    queryFn: ({ signal }) => templatesOf(api, 'view', signal),
    enabled: runtime !== null,
    retry: false,
  });
  const offered = templates.data ?? [];
  const chosen = offered.find((item) => item.name === template);
  const collections = useQuery({
    queryKey: ['template-collections'],
    queryFn: async ({ signal }) =>
      (
        await fetchAllPages<JsonApiResource>(
          api,
          `/api/${COLLECTIONS}`,
          [
            ['filter[systemCollection][eq]', 'false'],
            ['sort', 'displayName'],
            ['page[size]', '200'],
          ],
          { signal },
        )
      ).map((row) => {
        const a = (row.attributes ?? {}) as Readonly<Record<string, unknown>>;
        return { id: row.id, name: String(a.name), displayName: String(a.displayName ?? a.name) };
      }),
    enabled: chosen !== undefined,
  });
  const picked = collections.data?.find((item) => item.name === collection);
  const schema = useQuery({
    queryKey: ['template-schema', collection],
    queryFn: ({ signal }) => fetchCollectionDefinition(api, collection, { signal }),
    enabled: chosen !== undefined && collection !== '',
  });
  const fills = useMemo(() => {
    const found = new Map<string, ViewTemplateFill>();
    if (runtime !== null && schema.data !== undefined) {
      for (const item of templates.data ?? []) {
        found.set(item.name, runtime.fillViewTemplate(item.definition, 'view', schema.data));
      }
    }
    return found;
  }, [runtime, schema.data, templates.data]);
  const fill = chosen === undefined ? undefined : fills.get(chosen.name);
  let definition: ViewDefinition | null = EMPTY_DEFINITION;
  if (chosen !== undefined) {
    definition = fill === undefined ? null : filledDefinition(fill);
  }

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (definition === null) {
      return;
    }
    setBusy(true);
    setFailed(null);
    try {
      await api.post('/api/ui-views', {
        data: { type: 'ui-views', attributes: { name, displayName, area: 'app', published: false, definition } },
      });
      navigation.navigate(String(props.editRoute), { name });
    } catch (error) {
      // A template's refusal (a renderer a block lacks, say) is the server's to word (R14).
      setFailed((isApiError(error) ? error.detail : null) ?? t('core.builder.createFailed'));
      setBusy(false);
    }
  };
  const collectionRoute = routeOf(props.collectionRoute);
  return (
    <form className="grid max-w-md gap-3" onSubmit={(event) => void submit(event)}>
      {offered.length > 0 ? (
        <TemplatePicker
          name="view-new-template"
          legend={t('core.templateStart.startFrom')}
          value={template}
          onChange={setTemplate}
          options={[
            { value: '', label: t('core.templateStart.blank'), description: t('core.templateStart.blankHelp') },
            ...templateOptions(offered, copy, fills),
          ]}
        />
      ) : null}
      {chosen === undefined ? null : (
        <Field id="view-new-collection" label={t('core.templateStart.collection')} required>
          {(aria) => (
            <NativeSelect
              {...aria}
              data-testid="view-new-collection"
              value={collection}
              onChange={(event) => setCollection(event.target.value)}
            >
              <option value="" />
              {(collections.data ?? []).map((item) => (
                <option key={item.name} value={item.name}>
                  {item.displayName}
                </option>
              ))}
            </NativeSelect>
          )}
        </Field>
      )}
      {chosen === undefined ? null : (
        <Omissions
          fill={fill}
          collection={
            collectionRoute === undefined || picked === undefined
              ? undefined
              : { route: collectionRoute, id: picked.id }
          }
        />
      )}
      <Field id="view-new-display-name" label={t('core.builder.displayName')} required>
        {(aria) => <Input {...aria} value={displayName} onChange={(event) => setDisplayName(event.target.value)} />}
      </Field>
      <Field id="view-new-name" label={t('core.builder.name')} required>
        {(aria) => <Input {...aria} value={name} onChange={(event) => setName(event.target.value)} />}
      </Field>
      {failed === null ? null : <ErrorMessage>{failed}</ErrorMessage>}
      <Button type="submit" disabled={busy || name === '' || displayName === '' || definition === null}>
        {t('core.builder.create')}
      </Button>
    </form>
  );
}
