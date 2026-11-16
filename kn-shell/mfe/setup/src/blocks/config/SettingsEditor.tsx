// `kn.settings` (spec p2/19 R9, C2): every setting this admin may see, discovered from its
// definition and edited through its value schema with the shared JsonSchemaForm. Each row shows
// the effective value and where it comes from, apart from this tenant's own override; removing the
// override shows the inherited value again. Quotas have their own block (`kn.quotas`).
import { JsonSchemaForm } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { ApiError } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import {
  Badge,
  Button,
  EmptyState,
  ErrorMessage,
  Page,
  PageHeader,
  Skeleton,
  Table,
  TableCell,
  TableHeaderCell,
  TableRow,
  useT,
} from '@kn/ui';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';
import { sourceScope, tenantWritable } from './model.ts';
import { readSettings, removeOverride, type Setting, type StoredValue, saveOverride } from './settings.ts';

const shown = (value: unknown): string => (value === null ? 'null' : JSON.stringify(value));

function Editor({
  setting,
  override,
  onDone,
}: {
  readonly setting: Setting;
  readonly override: StoredValue | undefined;
  readonly onDone: () => void;
}): ReactNode {
  const t = useT();
  const api = useApi();
  const key = setting.attributes.key;
  const [draft, setDraft] = useState<Readonly<Record<string, unknown>>>({ value: setting.attributes.value });
  const [errors, setErrors] = useState<Readonly<Record<string, string>>>({});
  const [failure, setFailure] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const save = async () => {
    setBusy(true);
    setFailure(null);
    try {
      await saveOverride(api, key, override, draft.value);
      onDone();
    } catch (error) {
      if (error instanceof ApiError) {
        const fields: Record<string, string> = {};
        for (const item of error.errors) {
          const pointer = item.source?.pointer ?? '';
          fields[pointer.endsWith('/value') || pointer === '' ? '/value' : pointer] = item.detail ?? item.code ?? '';
        }
        setErrors(fields);
      }
      setFailure(t('core.settings.saveError'));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="grid gap-2" data-testid="setting-editor">
      <JsonSchemaForm
        idPrefix={`setting-${key}`}
        schema={{
          type: 'object',
          properties: {
            value: {
              ...(setting.attributes.definition?.schema ?? {}),
              title: setting.attributes.definition?.label ?? key,
            },
          },
        }}
        value={draft}
        onChange={setDraft}
        errors={errors}
        disabled={busy}
      />
      {failure === null ? null : <ErrorMessage title={failure} testId="error-message" />}
      <div className="flex gap-2">
        <Button size="sm" onClick={() => void save()} disabled={busy}>
          {t('core.settings.save')}
        </Button>
        <Button size="sm" variant="secondary" onClick={onDone} disabled={busy}>
          {t('core.settings.cancel')}
        </Button>
      </div>
    </div>
  );
}

export function SettingsEditor({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const api = useApi();
  const client = useQueryClient();
  const category = typeof props.category === 'string' && props.category !== '' ? props.category : null;
  const [editing, setEditing] = useState<string | null>(null);
  const read = useQuery({ queryKey: ['admin-settings'], queryFn: ({ signal }) => readSettings(api, signal) });
  const refresh = async () => {
    setEditing(null);
    await client.invalidateQueries({ queryKey: ['admin-settings'] });
  };
  const rows =
    read.data?.settings.filter(
      (setting) =>
        setting.attributes.definition?.quota === undefined &&
        (category === null || setting.attributes.definition?.category === category),
    ) ?? [];
  return (
    <Page testId="settings-editor">
      <PageHeader title={t('core.settings.title')} description={t('core.settings.description')} />
      {read.isPending ? <Skeleton /> : null}
      {read.isError ? (
        <ErrorMessage title={t('core.settings.error')} onRetry={() => void read.refetch()} testId="error-message" />
      ) : null}
      {read.data !== undefined && rows.length === 0 ? (
        <EmptyState title={t('core.settings.empty')} testId="empty-state" />
      ) : null}
      {rows.length === 0 ? null : (
        <Table>
          <thead>
            <TableRow>
              <TableHeaderCell>{t('core.settings.setting')}</TableHeaderCell>
              <TableHeaderCell>{t('core.settings.effective')}</TableHeaderCell>
              <TableHeaderCell>{t('core.settings.source')}</TableHeaderCell>
              <TableHeaderCell>{t('core.settings.override')}</TableHeaderCell>
              <TableHeaderCell>{t('core.settings.actions')}</TableHeaderCell>
            </TableRow>
          </thead>
          <tbody>
            {rows.map((setting) => {
              const key = setting.attributes.key;
              const definition = setting.attributes.definition;
              const override = read.data?.overrides.get(key);
              const writable = tenantWritable(definition);
              return (
                <TableRow key={key} data-testid="setting-row" data-key={key}>
                  <TableCell>
                    <div className="font-medium">{definition?.label ?? key}</div>
                    <div className="text-xs text-muted-fg">{key}</div>
                    {definition?.description === undefined ? null : (
                      <div className="text-xs">{definition.description}</div>
                    )}
                  </TableCell>
                  <TableCell>
                    {editing === key ? (
                      <Editor setting={setting} override={override} onDone={() => void refresh()} />
                    ) : (
                      <code className="text-xs">{shown(setting.attributes.value)}</code>
                    )}
                  </TableCell>
                  <TableCell>
                    <Badge testId="setting-effective-source">{sourceScope(setting.attributes.source)}</Badge>
                  </TableCell>
                  <TableCell>
                    {override === undefined ? (
                      <span className="text-xs text-muted-fg">{t('core.settings.inherited')}</span>
                    ) : (
                      <code className="text-xs" data-testid="setting-override">
                        {shown(override.attributes.value)}
                      </code>
                    )}
                  </TableCell>
                  <TableCell>
                    {writable && editing !== key ? (
                      <div className="flex gap-1">
                        <Button size="sm" variant="secondary" onClick={() => setEditing(key)}>
                          {t('core.settings.edit')}
                        </Button>
                        {override === undefined ? null : (
                          <Button
                            size="sm"
                            variant="secondary"
                            onClick={() => void removeOverride(api, override).then(refresh)}
                          >
                            {t('core.settings.reset')}
                          </Button>
                        )}
                      </div>
                    ) : null}
                  </TableCell>
                </TableRow>
              );
            })}
          </tbody>
        </Table>
      )}
    </Page>
  );
}
