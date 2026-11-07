// The record action `core.collections.delete` (spec p2/41; spec p1/11 → Collection detail, R19, C13),
// placed by `actions` on `kn.record-detail`: the confirmation flow over the collection's record, its
// display value as the server returned it standing alone in the dialog (R19), and the force step on
// `409 CONFIRMATION_REQUIRED`. Afterwards it opens the route one level up the current path (the list
// the record page sits under), when the table has one.

import { useDeleteRecord } from '@kn/sdk/react';
import type { RecordActionProps } from '@kn/shell-api';
import { useNavigation, useRouteTable } from '@kn/shell-api';
import { useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { PrivilegedConfirm } from '../confirm.tsx';
import { text } from '../props.ts';

/** The row whose path is the current row's without its last segment, such as a list over a detail. */
export function parentRoute(
  rows: readonly { readonly name: string; readonly path: string }[],
  current: { readonly path: string } | undefined,
): string | undefined {
  if (current === undefined) {
    return undefined;
  }
  const parent = current.path.replace(/\/[^/]+$/, '');
  return parent === current.path || parent === '' ? undefined : rows.find((row) => row.path === parent)?.name;
}

export function CollectionDeleteDialog({ collection, record, close }: RecordActionProps): ReactNode {
  const t = useT();
  const navigation = useNavigation();
  const table = useRouteTable();
  const remove = useDeleteRecord(collection);
  const name = text(record.attributes.name) ?? record.id;
  const displayName = text(record.attributes.displayName) ?? name;
  return (
    <PrivilegedConfirm
      open
      onOpenChange={(open) => {
        if (!open) {
          close();
        }
      }}
      title={t('core.collection.deleteTitle')}
      description={t('core.collection.deleteDescription', { name: displayName })}
      target={displayName === name ? name : `${displayName} (${name})`}
      onConfirm={async (force) => {
        await remove.mutateAsync({ id: record.id, confirmDestructive: force });
      }}
      onDone={() => {
        const list = parentRoute(table.rows, table.current);
        if (list !== undefined) {
          navigation.navigate(list);
        }
      }}
    />
  );
}
