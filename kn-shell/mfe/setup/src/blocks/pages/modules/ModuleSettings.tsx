// `kn.module-settings` (kn-dev spec p4/09 C12; spec p4/04 X4): the settings an installed version
// defines in its package's `module-settings.json`, each with a control from its `schema`
// (`@kn/blocks`' `JsonSchemaForm`), the install's value or the default, and the resolved values the
// module receives. Save sends `PATCH /api/tenant-modules/{id}` `{settings}` with the whole object:
// the install's stored values with the edited ones over them. A `400` shows at its key
// (`/data/attributes/settings/<key>`).
import { JsonSchemaForm } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { isApiError } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { usePermissions } from '@kn/shell-api';
import { Button, EmptyState, ErrorMessage, Section, Skeleton, useT } from '@kn/ui';
import { useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';
import { MODULE_SETTINGS_FILE, TENANT_MODULES, TENANT_MODULES_PATH } from '../../../api.ts';
import { text } from '../props.ts';
import { installKey, useInstall } from './ModuleHeader.tsx';
import { detailOf, isObject, type Json, objects, shown, str } from './model.ts';
import { useDeclaredVersion } from './version.ts';

const SETTINGS_POINTER = '/data/attributes/settings/';

/** A refused save's errors by setting key; an error at no key is under `''`. */
export function settingErrors(error: unknown): Readonly<Record<string, string>> {
  const errors: Record<string, string> = {};
  if (!isApiError(error)) {
    return errors;
  }
  for (const item of error.errors) {
    const pointer = item.source?.pointer ?? '';
    const key = pointer.startsWith(SETTINGS_POINTER)
      ? (pointer.slice(SETTINGS_POINTER.length).split('/')[0] ?? '').replaceAll('~1', '/').replaceAll('~0', '~')
      : '';
    errors[key] = [errors[key], item.detail ?? item.code ?? '']
      .filter((part) => part !== undefined && part !== '')
      .join(' ');
  }
  return errors;
}

export function ModuleSettings({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const client = useApi();
  const queries = useQueryClient();
  const permissions = usePermissions();
  const id = text(props.install) ?? '';
  const install = useInstall(id);
  const declared = useDeclaredVersion(install.data?.versionId ?? null);
  const [edited, setEdited] = useState<Json>({});
  const [errors, setErrors] = useState<Readonly<Record<string, string>>>({});
  const [busy, setBusy] = useState(false);
  const [saved, setSaved] = useState(false);
  if (id === '') {
    return null;
  }
  const failed = [install, declared].find((read) => read.isError);
  if (failed !== undefined) {
    return (
      <ErrorMessage
        detail={detailOf(failed.error, '')}
        requestId={isApiError(failed.error) ? failed.error.requestId : null}
        onRetry={() => void failed.refetch()}
        retryLabel={t('ui.error.retry')}
      />
    );
  }
  if (install.data === undefined || declared.data === undefined) {
    return <Skeleton className="h-24" />;
  }
  const file = declared.data.files.get(MODULE_SETTINGS_FILE);
  const definitions = objects(isObject(file) ? file.settings : []).filter((definition) => str(definition.key) !== null);
  if (definitions.length === 0) {
    return <EmptyState testId="module-settings-empty" title={t('setup.modules.settings.empty')} />;
  }
  const stored = install.data.settings;
  const resolved = install.data.resolvedSettings;
  const mayManage = permissions.systemPermissions.MANAGE_MODULES === true;

  async function save(): Promise<void> {
    setBusy(true);
    setErrors({});
    setSaved(false);
    try {
      await client.patch(`${TENANT_MODULES_PATH}/${id}`, {
        data: { type: TENANT_MODULES, id, attributes: { settings: { ...stored, ...edited } } },
      });
      setEdited({});
      setSaved(true);
      await queries.invalidateQueries({ queryKey: installKey(client.slug, id) });
    } catch (error) {
      const found = settingErrors(error);
      setErrors(
        Object.keys(found).length === 0 ? { '': detailOf(error, t('setup.modules.settings.saveFailed')) } : found,
      );
    } finally {
      setBusy(false);
    }
  }

  return (
    <div data-testid="module-settings" className="flex flex-col gap-4">
      {definitions.map((definition) => {
        const key = str(definition.key) as string;
        const description = str(definition.description);
        const value = Object.hasOwn(edited, key)
          ? edited[key]
          : Object.hasOwn(stored, key)
            ? stored[key]
            : definition.default;
        return (
          <div key={key} data-testid={`module-setting-${key}`} className="flex flex-col gap-1">
            <JsonSchemaForm
              idPrefix={`module-setting-${key}`}
              schema={{
                type: 'object',
                properties: {
                  value: {
                    ...(isObject(definition.schema) ? definition.schema : {}),
                    title: str(definition.displayName) ?? key,
                    ...(description === null ? {} : { description }),
                  },
                },
              }}
              value={{ value }}
              onChange={(next) => {
                setSaved(false);
                setEdited((current) => ({ ...current, [key]: next.value }));
              }}
              disabled={busy || !mayManage}
            />
            <span className="font-mono text-muted-fg text-xs">
              {key} · {t('setup.modules.settings.default')} {shown(definition.default)}
              {Object.hasOwn(resolved, key) ? ` · ${t('setup.modules.settings.resolved')} ${shown(resolved[key])}` : ''}
            </span>
            {errors[key] === undefined ? null : (
              <span data-testid={`module-setting-error-${key}`} role="alert" className="text-danger text-sm">
                {errors[key]}
              </span>
            )}
          </div>
        );
      })}
      {errors[''] === undefined ? null : (
        <ErrorMessage title={t('setup.modules.settings.saveFailed')} detail={errors['']} />
      )}
      {saved ? (
        <p data-testid="module-settings-saved" role="status" className="text-sm">
          {t('setup.modules.settings.saved')}
        </p>
      ) : null}
      {mayManage ? (
        <div>
          <Button testId="module-settings-save" disabled={busy} onClick={() => void save()}>
            {t('setup.modules.settings.save')}
          </Button>
        </div>
      ) : null}
      <Section title={t('setup.modules.settings.resolvedTitle')}>
        <pre className="overflow-x-auto text-xs">{JSON.stringify(resolved, null, 2)}</pre>
      </Section>
    </div>
  );
}
