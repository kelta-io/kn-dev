// "My profile" (kn-dev spec p8/27 R20, R21, R25): first and last name, locale, time zone and the
// read-only email. The values and the fields the caller may change come from `GET /api/me`
// (`firstName`, `lastName`, `ownLocale`, `timezone`, `meta.editable`); Save sends one
// `PATCH /api/me` with the changed fields (`null` = the workspace default) and re-reads `/api/me`,
// so the views' zone and locale follow without a reload. A field the server does not let this
// caller change shows read-only.
import { isApiError } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { Button, Dialog, Field, Input, NativeSelect, useT } from '@kn/ui';
import { type ReactNode, useEffect, useMemo, useState } from 'react';
import { useShell } from '../shell/context.tsx';

const FIELDS = ['firstName', 'lastName', 'locale', 'timezone'] as const;
type FieldName = (typeof FIELDS)[number];
type Values = Readonly<Record<FieldName, string>>;

interface Loaded {
  /** The caller's own id: a JSON:API update names its resource. */
  readonly id: string;
  readonly email: string;
  readonly values: Values;
  readonly editable: ReadonlySet<string>;
}

const isObject = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);
const text = (value: unknown): string => (typeof value === 'string' ? value : '');

/** The profile of a `GET /api/me` document. */
export function readProfile(document: unknown): Loaded {
  const data = isObject(document) && isObject(document.data) ? document.data : {};
  const a = isObject(data.attributes) ? data.attributes : {};
  const meta = isObject(document) && isObject(document.meta) ? document.meta : {};
  const editable = Array.isArray(meta.editable) ? meta.editable.filter((f): f is string => typeof f === 'string') : [];
  return {
    id: text(data.id),
    email: text(a.email),
    values: {
      firstName: text(a.firstName),
      lastName: text(a.lastName),
      locale: text(a.ownLocale),
      timezone: text(a.timezone),
    },
    editable: new Set(editable),
  };
}

/** The IANA zones the browser knows, `[]` where it cannot list them. */
export function browserZones(): string[] {
  const intl = Intl as unknown as { supportedValuesOf?: (key: string) => string[] };
  try {
    return intl.supportedValuesOf?.('timeZone') ?? [];
  } catch {
    return [];
  }
}

/** The `locale` choices: the workspace's `ui.locales`, plus the caller's own value when it is outside. */
export function localeChoices(setting: unknown, own: string): string[] {
  const listed = Array.isArray(setting) ? setting.filter((value): value is string => typeof value === 'string') : [];
  return own !== '' && !listed.includes(own) ? [...listed, own] : listed;
}

export function ProfileDialog({
  open,
  onOpenChange,
}: {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
}): ReactNode {
  const t = useT();
  const api = useApi();
  const shell = useShell();
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const [values, setValues] = useState<Values | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (!open) {
      return undefined;
    }
    const abort = new AbortController();
    setLoaded(null);
    setProblem(null);
    api.get<unknown>('/api/me', { signal: abort.signal }).then(
      (response) => {
        const profile = readProfile(response.data);
        setLoaded(profile);
        setValues(profile.values);
      },
      () => {
        if (!abort.signal.aborted) {
          setProblem(t('shell.profile.failed'));
        }
      },
    );
    return () => abort.abort();
  }, [open, api, t]);

  const zones = useMemo(() => {
    const own = loaded?.values.timezone ?? '';
    const all = browserZones();
    return own !== '' && !all.includes(own) ? [...all, own] : all;
  }, [loaded]);
  const locales = localeChoices(shell.settings['ui.locales'], loaded?.values.locale ?? '');

  const changed = useMemo(
    () =>
      loaded === null || values === null
        ? []
        : FIELDS.filter((field) => loaded.editable.has(field) && values[field] !== loaded.values[field]),
    [loaded, values],
  );

  const save = async (): Promise<void> => {
    if (loaded === null || values === null || changed.length === 0) {
      onOpenChange(false);
      return;
    }
    setBusy(true);
    setProblem(null);
    try {
      const attributes: Record<string, string | null> = {};
      for (const field of changed) {
        const value = values[field];
        attributes[field] = (field === 'locale' || field === 'timezone') && value === '' ? null : value;
      }
      await api.patch('/api/me', { data: { type: 'principals', id: loaded.id, attributes } });
      await shell.refreshMe();
      onOpenChange(false);
    } catch (error) {
      setProblem(
        isApiError(error) && error.status === 403
          ? t('shell.profile.refused')
          : (firstDetail(error) ?? t('shell.profile.failed')),
      );
    } finally {
      setBusy(false);
    }
  };

  const set = (field: FieldName, value: string): void =>
    setValues((current) => (current === null ? current : { ...current, [field]: value }));
  const locked = (field: FieldName): boolean => loaded === null || !loaded.editable.has(field);

  return (
    <Dialog open={open} onOpenChange={onOpenChange} title={t('shell.profile.title')} testId="profile-dialog">
      {loaded === null || values === null ? (
        problem === null ? null : (
          <p role="alert" className="text-danger text-sm">
            {problem}
          </p>
        )
      ) : (
        <form
          className="flex flex-col gap-3"
          onSubmit={(event) => {
            event.preventDefault();
            if (!busy) {
              void save();
            }
          }}
        >
          <Field id="profile-first-name" label={t('shell.profile.firstName')}>
            {(aria) => (
              <Input
                {...aria}
                value={values.firstName}
                disabled={locked('firstName')}
                testId="profile-first-name"
                onChange={(event) => set('firstName', event.target.value)}
              />
            )}
          </Field>
          <Field id="profile-last-name" label={t('shell.profile.lastName')}>
            {(aria) => (
              <Input
                {...aria}
                value={values.lastName}
                disabled={locked('lastName')}
                testId="profile-last-name"
                onChange={(event) => set('lastName', event.target.value)}
              />
            )}
          </Field>
          <Field id="profile-email" label={t('shell.profile.email')}>
            {(aria) => <Input {...aria} value={loaded.email} readOnly testId="profile-email" />}
          </Field>
          <Field id="profile-locale" label={t('shell.profile.locale')}>
            {(aria) => (
              <NativeSelect
                {...aria}
                value={values.locale}
                disabled={locked('locale')}
                testId="profile-locale"
                onChange={(event) => set('locale', event.target.value)}
              >
                <option value="">{t('shell.profile.default')}</option>
                {locales.map((locale) => (
                  <option key={locale} value={locale}>
                    {locale}
                  </option>
                ))}
              </NativeSelect>
            )}
          </Field>
          <Field id="profile-timezone" label={t('shell.profile.timezone')}>
            {(aria) => (
              <NativeSelect
                {...aria}
                value={values.timezone}
                disabled={locked('timezone')}
                testId="profile-timezone"
                onChange={(event) => set('timezone', event.target.value)}
              >
                <option value="">{t('shell.profile.default')}</option>
                {zones.map((zone) => (
                  <option key={zone} value={zone}>
                    {zone}
                  </option>
                ))}
              </NativeSelect>
            )}
          </Field>
          {problem === null ? null : (
            <p role="alert" data-testid="profile-problem" className="text-danger text-sm">
              {problem}
            </p>
          )}
          <div className="flex justify-end gap-2">
            <Button variant="secondary" onClick={() => onOpenChange(false)}>
              {t('ui.dialog.cancel')}
            </Button>
            <Button type="submit" testId="profile-save" disabled={busy || changed.length === 0}>
              {t('shell.profile.save')}
            </Button>
          </div>
        </form>
      )}
    </Dialog>
  );
}

/** The first error's detail of a refused write, else null. */
function firstDetail(error: unknown): string | null {
  if (!isApiError(error)) {
    return null;
  }
  const detail = error.errors[0]?.detail;
  return typeof detail === 'string' && detail !== '' ? detail : null;
}
