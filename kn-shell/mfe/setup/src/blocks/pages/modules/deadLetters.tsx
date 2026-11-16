// The record actions of a dead letter's page (kn-dev spec p4/09 C16; spec p4/05 C18):
// `core.modules.dead-letter-replay` confirms with the event type and event id, then posts one
// `tenant-module-dead-letter-replays` naming the letter; `core.modules.dead-letter-discard`
// confirms, then deletes the letter. Both return to the install's page, the route two segments up
// the letter's own path, when the table has it. `409 MODULE_NOT_ACTIVE` says the module must be
// active first and keeps the letter. Both need `MANAGE_MODULES`; the server decides.

import { useApi } from '@kn/sdk/react';
import type { RecordActionProps } from '@kn/shell-api';
import { useNavigation, useRouteTable } from '@kn/shell-api';
import { useT } from '@kn/ui';
import type { ReactNode } from 'react';
import {
  TENANT_MODULE_DEAD_LETTER_REPLAYS,
  TENANT_MODULE_DEAD_LETTER_REPLAYS_PATH,
  TENANT_MODULE_DEAD_LETTERS,
  TENANT_MODULE_DEAD_LETTERS_PATH,
} from '../../../api.ts';
import { PrivilegedConfirm } from '../confirm.tsx';
import { codeOf, detailOf, isObject, str } from './model.ts';

/** The row whose path is the current row's without its last `levels` segments. */
export function ancestorRoute(
  rows: readonly { readonly name: string; readonly path: string }[],
  current: { readonly path: string } | undefined,
  levels: number,
): string | undefined {
  if (current === undefined) {
    return undefined;
  }
  let path = current.path;
  for (let i = 0; i < levels; i += 1) {
    path = path.replace(/\/[^/]+$/, '');
  }
  return path === '' || path === current.path ? undefined : rows.find((row) => row.path === path)?.name;
}

/** The install a dead letter belongs to, from its `tenantModule` relationship. */
function installOf(record: RecordActionProps['record']): string | null {
  const relationship = (record as { relationships?: Record<string, unknown> }).relationships?.tenantModule;
  const data = isObject(relationship) ? relationship.data : null;
  return isObject(data) ? str(data.id) : null;
}

function useReturn(record: RecordActionProps['record']): () => void {
  const navigation = useNavigation();
  const table = useRouteTable();
  return () => {
    const route = ancestorRoute(table.rows, table.current, 2);
    const id = installOf(record);
    if (route !== undefined && id !== null) {
      navigation.navigate(route, { id });
    }
  };
}

const targetOf = (record: RecordActionProps['record']): string =>
  `${str(record.attributes.eventType) ?? ''} ${str(record.attributes.eventId) ?? record.id}`.trim();

export function DeadLetterReplayDialog({ record, close }: RecordActionProps): ReactNode {
  const t = useT();
  const client = useApi();
  const back = useReturn(record);
  return (
    <PrivilegedConfirm
      open
      onOpenChange={(open) => {
        if (!open) {
          close();
        }
      }}
      title={t('setup.modules.deadLetter.replayTitle')}
      description={t('setup.modules.deadLetter.replayDescription')}
      confirmLabel={t('setup.modules.deadLetter.replay')}
      tone="primary"
      target={targetOf(record)}
      testIds={{ dialog: 'dead-letter-replay', confirm: 'dead-letter-replay-confirm' }}
      renderError={(error) => (
        <p data-testid="dead-letter-replay-error" role="alert" className="text-danger text-sm">
          {codeOf(error) === 'MODULE_NOT_ACTIVE'
            ? t('setup.modules.deadLetter.notActive')
            : detailOf(error, t('setup.modules.deadLetter.replayFailed'))}
        </p>
      )}
      onConfirm={async () => {
        await client.post(TENANT_MODULE_DEAD_LETTER_REPLAYS_PATH, {
          data: {
            type: TENANT_MODULE_DEAD_LETTER_REPLAYS,
            relationships: { deadLetter: { data: { type: TENANT_MODULE_DEAD_LETTERS, id: record.id } } },
          },
        });
      }}
      onDone={back}
    />
  );
}

export function DeadLetterDiscardDialog({ record, close }: RecordActionProps): ReactNode {
  const t = useT();
  const client = useApi();
  const back = useReturn(record);
  return (
    <PrivilegedConfirm
      open
      onOpenChange={(open) => {
        if (!open) {
          close();
        }
      }}
      title={t('setup.modules.deadLetter.discardTitle')}
      description={t('setup.modules.deadLetter.discardDescription')}
      confirmLabel={t('setup.modules.deadLetter.discard')}
      target={targetOf(record)}
      testIds={{ dialog: 'dead-letter-discard', confirm: 'dead-letter-discard-confirm' }}
      onConfirm={async () => {
        await client.delete(`${TENANT_MODULE_DEAD_LETTERS_PATH}/${record.id}`);
      }}
      onDone={back}
    />
  );
}
