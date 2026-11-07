// `kn.config-editor` (spec p2/19 R1–R6, R12): one block for every config type. The type comes from
// the route (`configType`), its display name and read-only capability from the config registry
// (`/api/admin/config/types/{type}`), its list and form from the type's collection schema through
// the generic record blocks. No type has its own page: a new type gets an editor without code.
// Writes go through the generic record API (`/api/{type}`): the server's pipeline authorizes,
// validates and versions each one, and a stale write is a 409 the record form resolves.
import { RecordDetail, RecordForm, RecordList, type RouteNames } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { useApi } from '@kn/sdk/react';
import { ErrorMessage, Skeleton, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import type { ReactNode } from 'react';
import { ConfigHistory } from './ConfigHistory.tsx';

interface ConfigType {
  readonly attributes: {
    readonly name: string;
    readonly displayName?: string | null;
    readonly readOnly?: boolean;
  };
}

const text = (value: unknown): string | undefined => (typeof value === 'string' && value !== '' ? value : undefined);

export function ConfigEditor({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const api = useApi();
  const configType = text(props.configType);
  const id = text(props.id);
  const creating = props.mode === 'new';
  const listRoute = text(props.listRoute) ?? '';
  const routes: RouteNames = {
    list: listRoute,
    detail: text(props.recordRoute) ?? listRoute,
    new: text(props.newRoute),
    edit: text(props.recordRoute),
  };
  const type = useQuery({
    queryKey: ['config-type', configType],
    enabled: configType !== undefined,
    queryFn: async ({ signal }) =>
      (
        await api.get<{ readonly data: ConfigType }>(
          `/api/admin/config/types/${encodeURIComponent(configType ?? '')}`,
          { signal },
        )
      ).data.data,
  });
  if (configType === undefined) {
    return <ErrorMessage title={t('core.config.noType')} testId="error-message" />;
  }
  return (
    <div data-testid="config-editor" data-config-type={configType} className="flex flex-col gap-4">
      {type.isPending ? <Skeleton /> : null}
      {type.isError ? (
        <ErrorMessage title={t('core.config.typeError')} onRetry={() => void type.refetch()} testId="error-message" />
      ) : null}
      {type.data === undefined ? null : (
        <Editor
          configType={configType}
          title={type.data.attributes.displayName ?? configType}
          readOnly={type.data.attributes.readOnly === true}
          id={id}
          creating={creating}
          routes={routes}
        />
      )}
    </div>
  );
}

interface EditorProps {
  readonly configType: string;
  readonly title: string;
  readonly readOnly: boolean;
  readonly id: string | undefined;
  readonly creating: boolean;
  readonly routes: RouteNames;
}

function Editor({ configType, title, readOnly, id, creating, routes }: EditorProps): ReactNode {
  if (id === undefined && !creating) {
    return (
      <div data-testid="config-list">
        <RecordList
          collection={configType}
          title={title}
          routes={readOnly ? { list: routes.list, detail: routes.detail } : routes}
          rowActions={readOnly ? [] : ['edit', 'delete']}
        />
      </div>
    );
  }
  return (
    <>
      <div data-testid="config-form">
        {readOnly && id !== undefined ? (
          <RecordDetail collection={configType} id={id} routes={routes} actions={[]} />
        ) : (
          <RecordForm collection={configType} id={id} routes={routes} />
        )}
      </div>
      {id === undefined ? null : <ConfigHistory configType={configType} id={id} readOnly={readOnly} />}
    </>
  );
}
