// `kn.collection-header` (spec p2/41, was the collection detail page's header; spec p1/11 → Collection
// detail): the collection `id`'s display name, API name, status and description, Edit (the route
// `editRoute` names, with `{id}`, when the table has it) and Delete (`core.collections.delete`'s
// confirmation flow, its target as the server returned it). It reads the record `kn.record-detail`
// would read, from the same query cache.
import { RouteLink, useBlocks } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { classifyError, isApiError, type JsonApiResource } from '@kn/sdk';
import { useRecord } from '@kn/sdk/react';
import { useNavigation, usePermissions } from '@kn/shell-api';
import { Badge, Button, buttonVariants, ErrorMessage, Icon, PageHeader, Skeleton, useT } from '@kn/ui';
import { type ReactNode, useState } from 'react';
import { COLLECTIONS } from '../../../api.ts';
import { routeOf, text } from '../props.ts';
import { CollectionDeleteDialog } from './actions.tsx';

export function CollectionHeader({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const navigation = useNavigation();
  const permissions = usePermissions();
  const { fallbacks } = useBlocks();
  const id = text(props.id) ?? '';
  const editRoute = routeOf(props.editRoute);
  const collection = useRecord(COLLECTIONS, id, { enabled: id !== '' });
  const [deleting, setDeleting] = useState(false);
  if (id === '') {
    return null;
  }
  if (collection.isPending) {
    return <Skeleton className="h-8 w-64" />;
  }
  if (collection.isError) {
    const kind = classifyError(collection.error);
    if (kind === 'not-found') {
      return <fallbacks.NotFound what="collection" />;
    }
    if (kind === 'forbidden') {
      return <fallbacks.Forbidden />;
    }
    return (
      <ErrorMessage
        detail={isApiError(collection.error) ? collection.error.detail : null}
        requestId={isApiError(collection.error) ? collection.error.requestId : null}
        onRetry={() => void collection.refetch()}
        retryLabel={t('ui.error.retry')}
      />
    );
  }
  const record = collection.data.record;
  const a = record.attributes;
  const name = text(a.name) ?? id;
  const displayName = text(a.displayName) ?? name;
  const description = text(a.description);
  const active = a.active !== false;
  const canDelete = permissions.systemPermissions.CUSTOMIZE_APPLICATION === true;
  return (
    <div className="flex flex-col gap-2">
      <PageHeader
        title={displayName}
        titleTestId="collection-title"
        actions={
          <div className="flex gap-2">
            {editRoute !== undefined && navigation.has(editRoute) ? (
              <RouteLink
                route={editRoute}
                params={{ id }}
                testId="edit-button"
                className={buttonVariants({ variant: 'secondary' })}
              >
                <Icon name="pencil" />
                {t('core.collection.edit')}
              </RouteLink>
            ) : null}
            {canDelete ? (
              <Button variant="danger" testId="delete-button" onClick={() => setDeleting(true)}>
                <Icon name="trash" />
                {t('core.collection.delete')}
              </Button>
            ) : null}
          </div>
        }
      />
      <dl className="grid max-w-xl grid-cols-[auto_1fr] gap-x-6 gap-y-2 text-sm">
        <dt className="text-muted-fg">{t('core.collection.apiName')}</dt>
        <dd data-testid="collection-api-name" className="font-mono">
          {name}
        </dd>
        <dt className="text-muted-fg">{t('core.collection.status')}</dt>
        <dd data-testid="collection-status">
          <Badge tone={active ? 'success' : 'neutral'}>
            {t(active ? 'core.wizard.activeYes' : 'core.wizard.activeNo')}
          </Badge>
        </dd>
        {description === null ? null : (
          <>
            <dt className="text-muted-fg">{t('core.collection.description')}</dt>
            <dd data-testid="collection-description">{description}</dd>
          </>
        )}
      </dl>
      {deleting ? (
        <CollectionDeleteDialog
          collection={COLLECTIONS}
          record={record as unknown as JsonApiResource}
          close={() => setDeleting(false)}
        />
      ) : null}
    </div>
  );
}
