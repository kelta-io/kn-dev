// `kn.reporting-setup` (kn-dev spec p11/07 R24, R25): who may do what with reports, what a model is
// sent, the limits, and the slowest reports. It is a screen over rows that exist: a box is a
// `profile-system-permissions` row, the rest are this tenant's setting values, each written with that
// row's own permission. Save writes the changed controls one after another (`POST /api/operations`
// refuses permission rows); what was saved stays saved, a refusal shows at its control, and the next
// Save sends only what is left.
import { RouteLink } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { filterParam, isApiError, type JsonApiResource, sortParam } from '@kn/sdk';
import { recordKeys, useApi } from '@kn/sdk/react';
import { useNavigation, usePermissions } from '@kn/shell-api';
import {
  AlertDialog,
  Badge,
  Button,
  Checkbox,
  Field,
  Input,
  Page,
  PageHeader,
  Section,
  Skeleton,
  Switch,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeaderCell,
  TableRow,
  Textarea,
  useT,
} from '@kn/ui';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useEffect, useState } from 'react';
import { PROFILES, refOf, SYSTEM_GRANTS, systemWrites } from '../../core/profiles/grants.ts';
import { tenantWritable } from '../config/model.ts';
import { removeOverride, type Setting, saveOverride } from '../config/settings.ts';
import { useDiscard } from '../pages/collections/useDiscard.tsx';
import { run, useAll } from '../pages/profiles/GrantMatrix.tsx';
import { routeOf, text } from '../pages/props.ts';
import { ReadFailure } from './ReadFailure.tsx';
import {
  AI_SWITCHES,
  ALLOWED_DOMAINS,
  domainList,
  domainsOf,
  LEAVE_OUT_PERSONAL,
  LIMITS,
  limitOf,
  mostDomains,
  notDomains,
  REPORT_PERMISSIONS,
  rangeOf,
  readReportSettings,
} from './reporting.ts';
import { SlowestReports } from './SlowestReports.tsx';

/** A changed control: what Save does for it, or why it cannot be sent. */
interface Change {
  readonly id: string;
  readonly problem?: string | undefined;
  readonly write: () => Promise<unknown>;
}

const LINK = 'text-primary underline-offset-4 hover:underline';
const NOTE = 'text-muted-fg text-sm';

const boxId = (profile: string, permission: string): string => `reporting-${profile}-${permission}`;
const settingId = (key: string): string => `reporting-${key}`;

function without<T>(from: Readonly<Record<string, T>>, ids: readonly string[]): Readonly<Record<string, T>> {
  return Object.fromEntries(Object.entries(from).filter(([id]) => !ids.includes(id)));
}

/** A link to a route the person may open; else its text alone. */
function MaybeLink({
  route,
  params = {},
  children,
}: {
  readonly route: string | undefined;
  readonly params?: Readonly<Record<string, string>>;
  readonly children: ReactNode;
}): ReactNode {
  const navigation = useNavigation();
  return route !== undefined && navigation.has(route) ? (
    <RouteLink route={route} params={params} className={LINK}>
      {children}
    </RouteLink>
  ) : (
    children
  );
}

export function Reporting({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const api = useApi();
  const queries = useQueryClient();
  const navigation = useNavigation();
  const { systemPermissions, objectPermissions } = usePermissions();
  const { setChanged, dialog: leaving } = useDiscard(t('core.reporting.unsaved'));
  const profiles = useAll(PROFILES, [sortParam('name')]);
  const grants = useAll(SYSTEM_GRANTS, [
    filterParam(
      'permissionName',
      'in',
      REPORT_PERMISSIONS.map(({ name }) => name),
    ),
  ]);
  const settings = useQuery({
    queryKey: ['admin-settings', 'reporting'],
    queryFn: ({ signal }) => readReportSettings(api, signal),
  });
  // What the person changed, by control: a box or a switch as a boolean, a limit or the domains as typed.
  const [drafts, setDrafts] = useState<Readonly<Record<string, boolean | string>>>({});
  const [errors, setErrors] = useState<Readonly<Record<string, string>>>({});
  const [busy, setBusy] = useState(false);
  const [saved, setSaved] = useState(false);
  const [asking, setAsking] = useState(false);

  const access = profiles.isSuccess && grants.isSuccess ? { profiles: profiles.data, grants: grants.data } : null;
  const read = settings.isSuccess ? settings.data : null;
  const grantIds = new Map(access?.grants.map((row) => [boxId(refOf(row, 'profileId'), nameOf(row)), row.id]));

  const change = (id: string, value: boolean | string): void => {
    setDrafts((current) => ({ ...current, [id]: value }));
    setErrors((current) => without(current, [id]));
    setSaved(false);
  };
  const mayWrite = (setting: Setting): boolean => {
    const definition = setting.attributes.definition;
    return tenantWritable(definition) && systemPermissions[String(definition?.writePermission)] === true;
  };
  // The page opens with the setup permission; the reports of other people need their own.
  const mayManage = systemPermissions.MANAGE_REPORTS === true;
  const grantAccess = objectPermissions[SYSTEM_GRANTS];
  const mayGrant = (held: boolean): boolean => (held ? grantAccess?.canDelete : grantAccess?.canCreate) !== false;

  const changes: Change[] = [];
  for (const profile of access?.profiles ?? []) {
    for (const { name } of REPORT_PERMISSIONS) {
      const id = boxId(profile.id, name);
      const row = grantIds.get(id);
      const draft = drafts[id];
      if (draft !== undefined && draft !== (row !== undefined)) {
        const rows = new Map(row === undefined ? [] : [[name as string, row]]);
        const writes = systemWrites(profile.id, rows, new Set(draft === true ? [name] : []));
        changes.push({ id, write: () => run(api, writes) });
      }
    }
  }
  const changeSetting = (key: string, value: unknown, problem?: string, inherited?: number): void => {
    const existing = read?.overrides.get(key);
    changes.push({
      id: settingId(key),
      problem,
      // A limit set back to the most it may be is the inherited value again, not a copy of it.
      write: () =>
        existing !== undefined && value === inherited
          ? removeOverride(api, existing)
          : saveOverride(api, key, existing, value),
    });
  };
  for (const { key } of AI_SWITCHES) {
    const draft = drafts[settingId(key)];
    if (draft !== undefined && draft !== (read?.settings.get(key)?.attributes.value === true) && read !== null) {
      changeSetting(key, draft);
    }
  }
  for (const { key } of LIMITS) {
    const setting = read?.settings.get(key);
    const draft = drafts[settingId(key)];
    if (setting !== undefined && typeof draft === 'string' && draft.trim() !== String(setting.attributes.value)) {
      const inherited = read?.inherited.get(key);
      const range = rangeOf(setting, inherited);
      const value = limitOf(draft, range);
      changeSetting(key, value, value === null ? t('core.reporting.limits.range', range) : undefined, inherited);
    }
  }
  const domains = read?.settings.get(ALLOWED_DOMAINS);
  const typedDomains = drafts[settingId(ALLOWED_DOMAINS)];
  if (domains !== undefined && typeof typedDomains === 'string') {
    const value = domainsOf(typedDomains);
    if (value.join() !== domainList(domains.attributes.value).join()) {
      const wrong = notDomains(value, domains);
      const problem =
        wrong.length > 0
          ? t('core.reporting.domains.invalid', { domains: wrong.join(', ') })
          : value.length > mostDomains(domains)
            ? t('core.reporting.domains.tooMany', { max: mostDomains(domains) })
            : undefined;
      changeSetting(ALLOWED_DOMAINS, value, problem);
    }
  }
  const refused = changes.filter(({ id }) => errors[id] !== undefined).length;
  // An error stands at its control only while the control is still unsaved.
  const errorOf = (id: string): string | null => (changes.some((one) => one.id === id) ? (errors[id] ?? null) : null);

  const unsaved = changes.length > 0;
  useEffect(() => setChanged(unsaved), [setChanged, unsaved]);

  const save = async (): Promise<void> => {
    setBusy(true);
    setSaved(false);
    const done: string[] = [];
    const problems: Record<string, string> = {};
    for (const { id, problem, write } of changes) {
      if (problem !== undefined) {
        problems[id] = problem;
        continue;
      }
      try {
        await write();
        done.push(id);
      } catch (error) {
        problems[id] = (isApiError(error) ? error.detail : null) ?? t('core.reporting.saveFailed');
      }
    }
    // Read again before the drafts go, so no control shows its old value in between.
    await Promise.all([
      queries.invalidateQueries({ queryKey: recordKeys.collection(api.slug, SYSTEM_GRANTS) }),
      queries.invalidateQueries({ queryKey: ['admin-settings'] }),
    ]);
    setDrafts((current) => without(current, done));
    setErrors(problems);
    setSaved(true);
    setBusy(false);
  };

  const switches = AI_SWITCHES.flatMap((ai) => {
    const setting = read?.settings.get(ai.key);
    return setting === undefined ? [] : [{ ...ai, setting }];
  });
  const limits = LIMITS.flatMap((limit) => {
    const setting = read?.settings.get(limit.key);
    return setting === undefined ? [] : [{ ...limit, setting }];
  });
  const settingsState = settings.isPending ? (
    <Skeleton className="h-24 w-full" />
  ) : settings.isError ? (
    <ReadFailure
      error={settings.error}
      denied={t('core.reporting.settingsDenied')}
      onRetry={() => void settings.refetch()}
    />
  ) : null;
  const locked = <p className={NOTE}>{t('core.reporting.locked')}</p>;
  const builtInNote = 'reporting-built-in';
  const links = [
    { route: routeOf(props.reportsRoute), label: t('core.reporting.allReports') },
    { route: routeOf(props.schedulesRoute), label: t('core.reporting.allSchedules') },
  ].filter(({ route }) => route !== undefined && navigation.has(route));

  return (
    <Page testId="reporting">
      <PageHeader title={t('core.reporting.title')} description={t('core.reporting.description')} />

      <Section title={t('core.reporting.access.title')} testId="reporting-access">
        {profiles.isError || grants.isError ? (
          <ReadFailure
            error={profiles.error ?? grants.error}
            denied={t('core.reporting.access.denied')}
            onRetry={() => void Promise.all([profiles.refetch(), grants.refetch()])}
          />
        ) : access === null ? (
          <Skeleton className="h-48 w-full" />
        ) : (
          <>
            {access.profiles.some(isBuiltIn) ? (
              <p id={builtInNote} className={NOTE}>
                {t('core.reporting.access.builtIn')}
              </p>
            ) : null}
            {mayGrant(true) && mayGrant(false) ? null : locked}
            <Table aria-label={t('core.reporting.access.title')} testId="reporting-access-table">
              <TableHead>
                <TableRow>
                  <TableHeaderCell>{t('core.reporting.access.profile')}</TableHeaderCell>
                  {REPORT_PERMISSIONS.map(({ name, labelKey }) => (
                    <TableHeaderCell key={name}>{t(labelKey)}</TableHeaderCell>
                  ))}
                </TableRow>
              </TableHead>
              <TableBody>
                {access.profiles.map((profile) => {
                  const label = text(profile.attributes.name) ?? profile.id;
                  const builtIn = isBuiltIn(profile);
                  return (
                    <TableRow key={profile.id}>
                      <TableHeaderCell scope="row" className="text-fg text-sm">
                        <span className="flex flex-wrap items-center gap-2">
                          <MaybeLink route={routeOf(props.profileRoute)} params={{ id: profile.id }}>
                            {label}
                          </MaybeLink>
                          {builtIn ? <Badge>{t('core.profiles.builtIn')}</Badge> : null}
                        </span>
                      </TableHeaderCell>
                      {REPORT_PERMISSIONS.map(({ name, labelKey }) => {
                        const id = boxId(profile.id, name);
                        const held = grantIds.has(id);
                        const error = errorOf(id);
                        const describedBy = error !== null ? `${id}-error` : builtIn ? builtInNote : undefined;
                        return (
                          <TableCell key={name}>
                            <Checkbox
                              id={id}
                              aria-label={t('core.profiles.flagLabel', { name: label, action: t(labelKey) })}
                              aria-describedby={describedBy}
                              aria-invalid={error === null ? undefined : true}
                              checked={(drafts[id] ?? held) === true}
                              disabled={busy || builtIn || !mayGrant(held)}
                              onCheckedChange={(on) => change(id, on === true)}
                            />
                            {error === null ? null : (
                              <p id={`${id}-error`} role="alert" className="min-w-32 text-danger text-xs">
                                {error}
                              </p>
                            )}
                          </TableCell>
                        );
                      })}
                    </TableRow>
                  );
                })}
              </TableBody>
            </Table>
          </>
        )}
        <p className={NOTE}>{t('core.reporting.access.never')}</p>
      </Section>

      <Section title={t('core.reporting.ai.title')} testId="reporting-ai">
        {settingsState}
        {switches.every(({ setting }) => mayWrite(setting)) ? null : locked}
        {switches.map(({ key, labelKey, sentKey, setting }) => {
          const id = settingId(key);
          const stored = setting.attributes.value === true;
          return (
            <Field key={key} id={id} label={t(labelKey)} description={t(sentKey)} error={errorOf(id)}>
              {(aria) => (
                <Switch
                  {...aria}
                  checked={(drafts[id] ?? stored) === true}
                  disabled={busy || !mayWrite(setting)}
                  onCheckedChange={(on) => {
                    if (key === LEAVE_OUT_PERSONAL && !on && stored) {
                      setAsking(true);
                    } else {
                      change(id, on);
                    }
                  }}
                />
              )}
            </Field>
          );
        })}
      </Section>

      <Section title={t('core.reporting.limits.title')} testId="reporting-limits">
        {settingsState}
        {limits.every(({ setting }) => mayWrite(setting)) && (domains === undefined || mayWrite(domains))
          ? null
          : locked}
        <div className="grid gap-4 sm:grid-cols-2">
          {limits.map(({ key, labelKey, setting }) => {
            const id = settingId(key);
            const { max } = rangeOf(setting, read?.inherited.get(key));
            return (
              <Field
                key={key}
                id={id}
                label={t(labelKey)}
                description={t('core.reporting.limits.most', { max })}
                error={errorOf(id)}
              >
                {(aria) => (
                  <Input
                    {...aria}
                    inputMode="numeric"
                    value={String(drafts[id] ?? setting.attributes.value)}
                    disabled={busy || !mayWrite(setting)}
                    onChange={(event) => change(id, event.target.value)}
                  />
                )}
              </Field>
            );
          })}
        </div>
        {domains === undefined ? null : (
          <Field
            id={settingId(ALLOWED_DOMAINS)}
            label={t('core.reporting.domains.title')}
            description={t('core.reporting.domains.help')}
            error={errorOf(settingId(ALLOWED_DOMAINS))}
          >
            {(aria) => (
              <Textarea
                {...aria}
                spellCheck={false}
                autoCapitalize="none"
                value={String(typedDomains ?? domainList(domains.attributes.value).join('\n'))}
                disabled={busy || !mayWrite(domains)}
                onChange={(event) => change(settingId(ALLOWED_DOMAINS), event.target.value)}
              />
            )}
          </Field>
        )}
      </Section>

      <div className="sticky bottom-0 flex flex-wrap items-center gap-3 border-border border-t bg-bg py-3">
        <Button
          testId="reporting-save"
          disabled={busy || !unsaved}
          aria-busy={busy || undefined}
          onClick={() => void save()}
        >
          {t('core.reporting.save')}
        </Button>
        <p role="status" className="text-sm">
          {refused > 0
            ? t('core.reporting.notSaved', { count: refused })
            : saved && !unsaved
              ? t('core.reporting.saved')
              : null}
        </p>
      </div>

      <SlowestReports allowed={mayManage} />

      {!mayManage ? (
        <p className={NOTE}>{t('core.reporting.linksDenied')}</p>
      ) : links.length === 0 ? null : (
        <ul className="flex flex-wrap gap-4 text-sm">
          {links.map(({ route, label }) => (
            <li key={route}>
              <MaybeLink route={route}>{label}</MaybeLink>
            </li>
          ))}
        </ul>
      )}

      <AlertDialog
        open={asking}
        onOpenChange={setAsking}
        title={t('core.reporting.ai.confirmTitle')}
        description={t('core.reporting.ai.confirmDescription')}
        confirmLabel={t('core.reporting.ai.confirm')}
        cancelLabel={t('core.reporting.ai.keep')}
        testId="reporting-personal-dialog"
        onConfirm={() => {
          change(settingId(LEAVE_OUT_PERSONAL), false);
          setAsking(false);
        }}
      />
      {leaving}
    </Page>
  );
}

const nameOf = (grant: JsonApiResource): string => String(grant.attributes.permissionName);
const isBuiltIn = (profile: JsonApiResource): boolean => profile.attributes.isSystem === true;
