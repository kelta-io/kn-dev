// `kn.theme-editor` (spec p2/41, the `core.themes.edit` screen; spec p2/23 → Editor): one `ui-themes`
// row, read through the SDK, its colors edited in @kn/blocks' `ThemeTokens`. Save writes the row
// (`PATCH /api/ui-themes/{id}`; in `new` mode `POST`, starting from the built-in maps, then the
// `recordRoute` with `{id}`). Activate makes it the tenant's theme: the tenant value of
// `ui.theme.active` is the row's name (`/api/admin/setting-values`, changed in place on `409`).
import { ThemeTokens, useBlocks } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { type ApiClient, createSettingValue, isApiError, type UiThemeTokens, updateSettingValue } from '@kn/sdk';
import { useApi, useCreateRecord, useRecord, useUpdateRecord } from '@kn/sdk/react';
import { useNavigation } from '@kn/shell-api';
import { Button, DARK, ErrorMessage, Field, Input, LIGHT, Skeleton, toast, useT } from '@kn/ui';
import { type ReactNode, type RefObject, useLayoutEffect, useRef, useState } from 'react';
import { THEMES } from '../../../api.ts';
import { routeOf, text } from '../props.ts';

/** The tenant setting a theme's name activates. */
export const ACTIVE_THEME = 'ui.theme.active';

/** The stored value's id of a `409` `CONFLICT`, else null. */
function conflictId(error: unknown): string | null {
  if (!isApiError(error) || error.status !== 409 || error.code !== 'CONFLICT') {
    return null;
  }
  const id = (error.errors[0]?.meta as Readonly<Record<string, unknown>> | undefined)?.id;
  return typeof id === 'string' && id !== '' ? id : null;
}

/** Stores `name` as this tenant's `ui.theme.active`: a new value, or a change to its own. */
export async function activateTheme(client: ApiClient, name: string): Promise<void> {
  try {
    await createSettingValue(client, { key: ACTIVE_THEME, scope: 'tenant', value: name });
  } catch (error) {
    const id = conflictId(error);
    if (id === null) {
      throw error;
    }
    await updateSettingValue(client, id, name);
  }
}

const BUILT_IN: UiThemeTokens = { light: { ...LIGHT }, dark: { ...DARK } };

/**
 * Keeps ThemeTokens' previews out of the accessibility tree and the tab order: their sample buttons
 * ("Save", "Delete") are pictures of the theme, not controls, and must not answer for the editor's
 * own Save. Remove once @kn/blocks marks its previews inert itself.
 */
function useInertPreviews(ref: RefObject<HTMLElement | null>): void {
  useLayoutEffect(() => {
    for (const preview of ref.current?.querySelectorAll('[data-testid^="theme-preview-"]') ?? []) {
      preview.setAttribute('inert', '');
      preview.setAttribute('aria-hidden', 'true');
    }
  });
}

function imageOrigins(value: unknown): readonly string[] {
  return Array.isArray(value) ? value.filter((origin): origin is string => typeof origin === 'string') : [];
}

export function ThemeEditor({ props }: ViewComponentProps): ReactNode {
  const id = text(props.id) ?? '';
  const isNew = text(props.mode) === 'new' || id === '';
  return isNew ? <NewTheme props={props} /> : <ExistingTheme id={id} />;
}

function ExistingTheme({ id }: { readonly id: string }): ReactNode {
  const t = useT();
  const client = useApi();
  const { settings } = useBlocks();
  const record = useRecord(THEMES, id);
  const update = useUpdateRecord(THEMES);
  const [tokens, setTokens] = useState<UiThemeTokens | null>(null);
  const [activating, setActivating] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  useInertPreviews(root);
  if (record.isPending) {
    return <Skeleton className="h-64 w-full" />;
  }
  if (record.isError) {
    return (
      <ErrorMessage
        detail={isApiError(record.error) ? record.error.detail : null}
        requestId={isApiError(record.error) ? record.error.requestId : null}
        onRetry={() => void record.refetch()}
        retryLabel={t('ui.error.retry')}
      />
    );
  }
  const attributes = record.data.record.attributes as unknown as Readonly<Record<string, unknown>>;
  const name = text(attributes.name) ?? '';
  const stored = (attributes.tokens ?? null) as UiThemeTokens | null;
  const save = async (): Promise<void> => {
    try {
      await update.mutateAsync({ id, attributes: { tokens: tokens ?? stored ?? BUILT_IN }, ifMatch: record.data.etag });
      setTokens(null);
      toast(t('core.themes.saved'), 'success');
    } catch (error) {
      toast(isApiError(error) ? (error.detail ?? t('core.themes.failed')) : t('core.themes.failed'), 'danger');
    }
  };
  const activate = async (): Promise<void> => {
    setActivating(true);
    try {
      await activateTheme(client, name);
      toast(t('core.themes.activated', { name: text(attributes.displayName) ?? name }), 'success');
    } catch (error) {
      toast(isApiError(error) ? (error.detail ?? t('core.themes.failed')) : t('core.themes.failed'), 'danger');
    } finally {
      setActivating(false);
    }
  };
  return (
    <div ref={root} data-testid="theme-editor" className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <p className="text-sm">
          <span className="font-medium">{text(attributes.displayName) ?? name}</span>{' '}
          <span className="font-mono text-muted-fg">{name}</span>
        </p>
        <div className="flex gap-2">
          <Button
            variant="secondary"
            testId="theme-editor-activate"
            disabled={activating || name === ''}
            aria-busy={activating || undefined}
            onClick={() => void activate()}
          >
            {t('core.themes.activate')}
          </Button>
          <Button
            testId="theme-editor-save"
            disabled={update.isPending}
            aria-busy={update.isPending || undefined}
            onClick={() => void save()}
          >
            {t('core.themes.save')}
          </Button>
        </div>
      </div>
      <ThemeTokens
        value={tokens ?? stored}
        logo={(attributes.logo ?? null) as Parameters<typeof ThemeTokens>[0]['logo']}
        imageOrigins={imageOrigins(settings['edge.image-origins'])}
        onChange={setTokens}
      />
    </div>
  );
}

function NewTheme({ props }: { readonly props: ViewComponentProps['props'] }): ReactNode {
  const t = useT();
  const navigation = useNavigation();
  const create = useCreateRecord(THEMES);
  const recordRoute = routeOf(props.recordRoute);
  const [name, setName] = useState('');
  const [displayName, setDisplayName] = useState('');
  const [tokens, setTokens] = useState<UiThemeTokens>(BUILT_IN);
  const root = useRef<HTMLDivElement>(null);
  useInertPreviews(root);
  const save = async (): Promise<void> => {
    try {
      const response = await create.mutateAsync({ attributes: { name, displayName, tokens } });
      const created = response.data.data.id;
      toast(t('core.themes.saved'), 'success');
      if (recordRoute !== undefined) {
        navigation.navigate(recordRoute, { id: created });
      }
    } catch (error) {
      toast(isApiError(error) ? (error.detail ?? t('core.themes.failed')) : t('core.themes.failed'), 'danger');
    }
  };
  return (
    <div ref={root} data-testid="theme-editor" className="flex flex-col gap-4">
      <div className="grid max-w-xl gap-4">
        <Field id="theme-editor-display-name" label={t('core.themes.displayName')} required>
          {(aria) => (
            <Input
              {...aria}
              testId="theme-editor-display-name"
              value={displayName}
              onChange={(event) => setDisplayName(event.target.value)}
            />
          )}
        </Field>
        <Field id="theme-editor-name" label={t('core.themes.name')} description={t('core.themes.nameHint')} required>
          {(aria) => (
            <Input
              {...aria}
              testId="theme-editor-name"
              autoComplete="off"
              value={name}
              onChange={(event) => setName(event.target.value)}
            />
          )}
        </Field>
      </div>
      <div className="flex justify-end">
        <Button
          testId="theme-editor-save"
          disabled={create.isPending || name.trim() === '' || displayName.trim() === ''}
          aria-busy={create.isPending || undefined}
          onClick={() => void save()}
        >
          {t('core.themes.save')}
        </Button>
      </div>
      <ThemeTokens value={tokens} onChange={setTokens} />
    </div>
  );
}
