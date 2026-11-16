// `kn.module-plan` (kn-dev spec p4/09 C9, C10): the plan of an install, an upgrade or an uninstall,
// and the consent that applies it. The block posts `POST /api/tenant-module-plans` on mount and after
// every change of its inputs (on an uninstall, `removeData`) and shows each section of the answer
// (spec p4/03 Annex B) as the server stated it: a disclosure, a blocker and a widening are never
// reworded (spec D3). Consent is an explicit act on one digest: the dialog names the module outside
// any message row (spec p2/41 R19), its consent checkbox starts unchecked and resets whenever the
// plan changes, and one confirm sends one `POST /api/tenant-module-applies` with that digest.
// `409 PLAN_STALE` plans again and shows the notice, so the admin reviews and consents again. The
// block holds no secret: no principal token passes through the browser (spec C18).
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { isApiError } from '@kn/sdk';
import { recordKeys, useApi } from '@kn/sdk/react';
import { useNavigation, usePermissions } from '@kn/shell-api';
import { Badge, Button, Checkbox, Dialog, ErrorMessage, Label, Section, Skeleton, Switch, useT } from '@kn/ui';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useId, useRef, useState } from 'react';
import {
  COLLECTIONS,
  MODULE_VERSIONS,
  MODULE_VERSIONS_PATH,
  TENANT_MODULE_APPLIES,
  TENANT_MODULE_APPLIES_PATH,
  TENANT_MODULE_PLANS,
  TENANT_MODULE_PLANS_PATH,
  TENANT_MODULES,
  TENANT_MODULES_PATH,
} from '../../../api.ts';
import { routeOf, text } from '../props.ts';
import {
  codeOf,
  detailOf,
  type Finding,
  isObject,
  type Json,
  type ModulePlanData,
  metaOf,
  type Operation,
  objects,
  operationOf,
  readFindings,
  readInstall,
  readPlan,
  readResource,
  readVersion,
  relatedId,
  reviewable,
  shown,
  str,
  strings,
} from './model.ts';

/** The relationships of a plan or an apply of `operation` (kn-protocol `operationRules`). */
function relationshipsOf(operation: Operation, version: string | null, install: string | null): Json {
  const moduleVersion = { data: { type: MODULE_VERSIONS, id: version } };
  const tenantModule = { data: { type: TENANT_MODULES, id: install } };
  if (operation === 'install') {
    return { moduleVersion };
  }
  return operation === 'upgrade' ? { moduleVersion, tenantModule } : { tenantModule };
}

function FindingList({
  findings,
  testId,
  itemTestId,
  tone,
}: {
  readonly findings: readonly Finding[];
  readonly testId: string;
  readonly itemTestId: string;
  readonly tone: 'danger' | 'warning';
}): ReactNode {
  return (
    <ul data-testid={testId} className="flex flex-col gap-2 text-sm">
      {findings.map((finding, index) => {
        const file = str(finding.meta.file);
        const key = str(finding.meta.key);
        const where = [finding.pointer, file, key].filter((part) => part !== null && part !== '').join(' ');
        return (
          <li key={index} data-testid={`${itemTestId}-${finding.code}`} className="flex flex-wrap items-baseline gap-2">
            <Badge tone={tone}>{finding.code}</Badge>
            <span>{finding.detail}</span>
            {where === '' ? null : <span className="font-mono text-muted-fg">{where}</span>}
          </li>
        );
      })}
    </ul>
  );
}

function Grants({ plan }: { readonly plan: ModulePlanData }): ReactNode {
  const t = useT();
  const flags = (grant: Json): ReactNode => (
    <>
      {grant.setupGrade === true ? <Badge tone="warning">{t('setup.modules.plan.setupGrade')}</Badge> : null}
      {grant.dataWide === true ? <Badge tone="warning">{t('setup.modules.plan.dataWide')}</Badge> : null}
      {grant.own === true ? <Badge>{t('setup.modules.plan.own')}</Badge> : null}
    </>
  );
  return (
    <ul className="flex flex-col gap-1 text-sm">
      {plan.grants.system.map((grant) => (
        <li key={`s ${shown(grant.name)}`} className="flex flex-wrap items-center gap-2">
          <span className="font-mono">{shown(grant.name)}</span>
          {flags(grant)}
        </li>
      ))}
      {plan.grants.objects.map((grant) => (
        <li key={`o ${shown(grant.collection)}`} className="flex flex-wrap items-center gap-2">
          <span className="font-mono">{shown(grant.collection)}</span>
          <span>{strings(grant.actions).join(', ')}</span>
          {grant.own === true ? <Badge>{t('setup.modules.plan.own')}</Badge> : null}
        </li>
      ))}
      {plan.grants.fields.map((grant) => (
        <li key={`f ${shown(grant.collection)} ${shown(grant.field)}`} className="flex flex-wrap items-center gap-2">
          <span className="font-mono">
            {shown(grant.collection)}.{shown(grant.field)}
          </span>
          <span>{shown(grant.visibility)}</span>
          {grant.own === true ? <Badge>{t('setup.modules.plan.own')}</Badge> : null}
        </li>
      ))}
    </ul>
  );
}

const CAPABILITY_LISTS = [COLLECTIONS, 'events', 'operations', 'eventTypes', 'reads', 'writes', 'methods'] as const;

function Capability({ entry }: { readonly entry: Json }): ReactNode {
  const t = useT();
  const key = str(entry.key) ?? str(entry.port) ?? '';
  const disclosure = str(entry.disclosure);
  return (
    <li className="flex flex-col gap-1">
      <span className="flex flex-wrap items-center gap-2">
        <Badge>{shown(entry.kind)}</Badge>
        <span className="font-mono">{key}</span>
        {str(entry.runtime) === null ? null : <span className="text-muted-fg">{shown(entry.runtime)}</span>}
        {str(entry.path) === null ? null : <span className="font-mono">{shown(entry.path)}</span>}
        {entry.kind !== 'route' ? null : (
          <Badge tone={entry.auth === 'public' ? 'warning' : 'neutral'}>
            {entry.auth === 'public' ? t('setup.modules.plan.public') : shown(entry.permission)}
          </Badge>
        )}
        {entry.guestWritable === true ? <Badge tone="danger">{t('setup.modules.plan.guestWritable')}</Badge> : null}
      </span>
      {CAPABILITY_LISTS.map((name) => {
        const values = entry[name];
        return Array.isArray(values) && values.length > 0 ? (
          <span key={name} className="text-muted-fg">
            {name}: {values.map(shown).join(', ')}
          </span>
        ) : null;
      })}
      {disclosure === null ? null : <span>{disclosure}</span>}
    </li>
  );
}

function PackageSection({ plan }: { readonly plan: ModulePlanData }): ReactNode {
  const t = useT();
  const records = (step: Json): string => {
    if (!Object.hasOwn(step, 'records')) {
      return '';
    }
    return step.records === null
      ? t('setup.modules.plan.recordsHidden')
      : t('setup.modules.plan.records', { count: typeof step.records === 'number' ? step.records : 0 });
  };
  const stays = plan.dataStays;
  return (
    <div className="flex flex-col gap-2 text-sm">
      <ul className="flex flex-col gap-1">
        {plan.steps.map((step) => (
          <li key={`${shown(step.type)} ${shown(step.key)}`} className="flex flex-wrap items-center gap-2">
            <Badge tone={step.action === 'delete' ? 'danger' : 'neutral'}>{shown(step.decision)}</Badge>
            <span>{shown(step.type)}</span>
            <span className="font-mono">{shown(step.key)}</span>
            <span className="text-muted-fg">{records(step)}</span>
          </li>
        ))}
      </ul>
      {plan.adopted.length === 0 ? null : (
        <p>
          {t('setup.modules.plan.adopted')}{' '}
          {plan.adopted.map((item) => `${shown(item.type)} ${shown(item.key)}`).join(', ')}
        </p>
      )}
      {plan.kept.length === 0 ? null : (
        <ul className="flex flex-col gap-1">
          {plan.kept.map((item) => (
            <li key={`${shown(item.type)} ${shown(item.key)}`} className="flex flex-wrap items-center gap-2">
              <Badge>{t('setup.modules.plan.kept')}</Badge>
              <span>{shown(item.type)}</span>
              <span className="font-mono">{shown(item.key)}</span>
              <span className="text-muted-fg">{shown(item.reason)}</span>
            </li>
          ))}
        </ul>
      )}
      {stays === null ? null : (
        <p>
          {shown(stays.note)} {strings(stays.collections).join(', ')}
        </p>
      )}
    </div>
  );
}

function Lines({ items }: { readonly items: readonly string[] }): ReactNode {
  return (
    <ul className="flex flex-col gap-1 text-sm">
      {items.map((item) => (
        <li key={item} className="break-words font-mono">
          {item}
        </li>
      ))}
    </ul>
  );
}

const widenedLine = (entry: Json): string =>
  `${shown(entry.kind)} ${shown(entry.file)}${shown(entry.pointer)}: ${shown(entry.before)} → ${shown(entry.after)}`;
const stepLine = (entry: Json): string => `${shown(entry.type)} ${shown(entry.key)}`;

interface Target {
  readonly name: string;
  readonly source: string | null;
  readonly baseUrl: string | null;
  readonly author: string | null;
}

export function ModulePlan({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const client = useApi();
  const queries = useQueryClient();
  const navigation = useNavigation();
  const permissions = usePermissions();
  const switchId = useId();
  const acceptId = useId();
  const allowId = useId();
  const operation = operationOf(props.operation);
  const version = operation === 'uninstall' ? null : text(props.version);
  const install = operation === 'install' ? null : text(props.install);
  const routes = isObject(props.routes) ? props.routes : {};
  const doneRoute = routeOf(routes.done);
  const listRoute = routeOf(routes.list);
  const [removeData, setRemoveData] = useState(false);
  const [changed, setChanged] = useState(false);
  const [dialog, setDialog] = useState<string | null>(null);
  const [accepted, setAccepted] = useState(false);
  const [allowed, setAllowed] = useState(false);
  const [busy, setBusy] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [result, setResult] = useState<string | null>(null);
  const [serverBlockers, setServerBlockers] = useState<{ digest: string; findings: readonly Finding[] } | null>(null);
  const [serverSteps, setServerSteps] = useState<{ digest: string; steps: readonly Json[] } | null>(null);
  const sending = useRef(false);
  const ready =
    operation !== null &&
    (operation === 'uninstall' || version !== null) &&
    (operation === 'install' || install !== null);
  const planKey = [
    ...recordKeys.all(client.slug),
    TENANT_MODULE_PLANS,
    operation,
    version,
    install,
    operation === 'uninstall' && removeData,
  ] as const;

  const plan = useQuery({
    queryKey: planKey,
    enabled: ready,
    // A plan is never reused: what the admin consents to is what the server just computed.
    gcTime: 0,
    staleTime: 0,
    retry: false,
    refetchOnWindowFocus: false,
    queryFn: async () => {
      const current = operation as Operation;
      const answer = await client.post<{ data?: { attributes?: unknown } }>(TENANT_MODULE_PLANS_PATH, {
        data: {
          type: TENANT_MODULE_PLANS,
          attributes: current === 'uninstall' ? { operation: current, removeData } : { operation: current },
          relationships: relationshipsOf(current, version, install),
        },
      });
      const parsed = readPlan(answer.data.data?.attributes);
      if (parsed === null) {
        throw new Error(t('setup.modules.plan.failed'));
      }
      return parsed;
    },
  });
  const target = useQuery({
    queryKey: [...recordKeys.all(client.slug), 'module-plan-target', version, install],
    enabled: ready,
    queryFn: async ({ signal }): Promise<Target | null> => {
      if (version !== null) {
        const read = readVersion(
          (await client.get<{ data?: unknown }>(`${MODULE_VERSIONS_PATH}/${version}`, { signal })).data.data,
        );
        return read === null
          ? null
          : { name: read.name, source: read.source, baseUrl: read.baseUrl, author: read.author };
      }
      const read = readInstall(
        (await client.get<{ data?: unknown }>(`${TENANT_MODULES_PATH}/${install}`, { signal })).data.data,
      );
      return read === null ? null : { name: read.name, source: read.source, baseUrl: read.baseUrl, author: null };
    },
  });

  if (!ready) {
    return <ErrorMessage testId="module-plan-error" title={t('setup.modules.plan.misconfigured')} />;
  }
  const data = plan.data ?? null;
  const digest = data?.digest ?? null;
  // The consent belongs to one digest: a new plan closes the dialog's state with the old one.
  const open = dialog !== null && dialog === digest;
  const blockers =
    serverBlockers !== null && serverBlockers.digest === digest && serverBlockers.findings.length > 0
      ? serverBlockers.findings
      : (data?.blockers ?? []);
  const destructive =
    serverSteps !== null && serverSteps.digest === digest && serverSteps.steps.length > 0
      ? serverSteps.steps
      : (data?.destructive ?? []);
  const mayApply = permissions.systemPermissions.MANAGE_MODULES === true;
  const name = target.data?.name ?? data?.moduleId ?? '';
  const versions =
    data === null
      ? ''
      : data.operation === 'upgrade'
        ? `${data.fromVersion ?? ''} → ${data.toVersion ?? ''}`
        : (data.toVersion ?? data.fromVersion ?? '');
  const targetLine = data === null ? '' : `${name} (${data.moduleId}) ${versions}`;

  function review(): void {
    setAccepted(false);
    setAllowed(false);
    setRefusal(null);
    setDialog(digest);
  }

  async function confirm(current: ModulePlanData): Promise<void> {
    if (sending.current) {
      return;
    }
    sending.current = true;
    setBusy(true);
    setRefusal(null);
    try {
      const answer = await client.post<{ data?: unknown; meta?: unknown }>(TENANT_MODULE_APPLIES_PATH, {
        data: {
          type: TENANT_MODULE_APPLIES,
          attributes: {
            operation: current.operation,
            planDigest: current.digest,
            allowDestructive: allowed,
            ...(current.operation === 'uninstall' ? { removeData } : {}),
          },
          relationships: relationshipsOf(current.operation, version, install),
        },
      });
      const meta = isObject(answer.data.meta) ? answer.data.meta : {};
      setDialog(null);
      if (meta.outcome === 'no-changes') {
        setResult(t('setup.modules.plan.noChanges'));
        return;
      }
      if (current.operation === 'uninstall') {
        if (listRoute !== undefined && navigation.has(listRoute)) {
          navigation.navigate(listRoute);
        }
        return;
      }
      const applied = readResource(answer.data.data);
      const id = (applied === null ? null : relatedId(applied, 'tenantModule')) ?? install;
      if (id !== null && doneRoute !== undefined && navigation.has(doneRoute)) {
        navigation.navigate(doneRoute, { id });
      } else {
        setResult(t('setup.modules.plan.applied'));
      }
    } catch (error) {
      const code = codeOf(error);
      if (isApiError(error) && error.status === 409 && code === 'PLAN_STALE') {
        // Nothing was applied: the admin reviews the new plan and consents again (R4).
        setDialog(null);
        setChanged(true);
        await queries.invalidateQueries({ queryKey: planKey });
      } else if (isApiError(error) && error.status === 409 && code === 'PLAN_BLOCKED') {
        setDialog(null);
        setServerBlockers({ digest: current.digest, findings: readFindings(metaOf(error).blockers) });
      } else if (isApiError(error) && error.status === 409 && code === 'DESTRUCTIVE_NOT_ALLOWED') {
        setServerSteps({ digest: current.digest, steps: objects(metaOf(error).steps) });
        setRefusal(detailOf(error, t('setup.modules.plan.applyFailed')));
      } else {
        setRefusal(detailOf(error, t('setup.modules.plan.applyFailed')));
      }
    } finally {
      sending.current = false;
      setBusy(false);
    }
  }

  const reviewLabel =
    operation === 'upgrade'
      ? t('setup.modules.plan.reviewUpgrade')
      : operation === 'uninstall'
        ? t('setup.modules.plan.reviewUninstall')
        : t('setup.modules.plan.reviewInstall');
  const ui = data?.ui ?? null;
  const uiDisclosure = str(ui?.disclosure);

  return (
    <div data-testid="module-plan" className="flex flex-col gap-4">
      {changed ? (
        <p data-testid="module-plan-changed" role="status" className="rounded border border-warning p-3 text-sm">
          {t('setup.modules.plan.changed')}
        </p>
      ) : null}
      {operation === 'uninstall' ? (
        <div className="flex items-center gap-2">
          <Switch
            id={switchId}
            testId="module-plan-remove-data"
            checked={removeData}
            onCheckedChange={(value) => setRemoveData(value === true)}
          />
          <Label htmlFor={switchId}>{t('setup.modules.plan.removeData')}</Label>
        </div>
      ) : null}
      {plan.isPending ? (
        <Skeleton className="h-40" />
      ) : plan.isError || data === null ? (
        <ErrorMessage
          testId="module-plan-error"
          title={t('setup.modules.plan.failed')}
          detail={detailOf(plan.error, '')}
          requestId={isApiError(plan.error) ? plan.error.requestId : null}
          onRetry={() => void plan.refetch()}
          retryLabel={t('ui.error.retry')}
        />
      ) : (
        <>
          <dl data-testid="module-plan-summary" className="grid max-w-2xl grid-cols-[auto_1fr] gap-x-6 gap-y-1 text-sm">
            <dt className="text-muted-fg">{t('setup.modules.plan.module')}</dt>
            <dd>
              {name} <span className="font-mono">{data.moduleId}</span>
            </dd>
            <dt className="text-muted-fg">{t('setup.modules.plan.version')}</dt>
            <dd className="font-mono">{versions}</dd>
            {target.data?.source == null ? null : (
              <>
                <dt className="text-muted-fg">{t('setup.modules.plan.source')}</dt>
                <dd>{target.data.source}</dd>
              </>
            )}
            {target.data?.baseUrl == null ? null : (
              <>
                <dt className="text-muted-fg">{t('setup.modules.plan.baseUrl')}</dt>
                <dd className="break-all font-mono">{target.data.baseUrl}</dd>
              </>
            )}
            {target.data?.author == null ? null : (
              <>
                <dt className="text-muted-fg">{t('setup.modules.plan.author')}</dt>
                <dd>{target.data.author}</dd>
              </>
            )}
          </dl>
          {data.empty ? (
            <p data-testid="module-plan-empty" role="status" className="text-sm">
              {t('setup.modules.plan.empty')}
            </p>
          ) : null}
          {blockers.length === 0 ? null : (
            <Section title={t('setup.modules.plan.blockers')}>
              <FindingList
                findings={blockers}
                testId="module-plan-blockers"
                itemTestId="module-plan-blocker"
                tone="danger"
              />
            </Section>
          )}
          {data.warnings.length === 0 ? null : (
            <Section title={t('setup.modules.plan.warnings')}>
              <FindingList
                findings={data.warnings}
                testId="module-plan-warnings"
                itemTestId="module-plan-warning"
                tone="warning"
              />
            </Section>
          )}
          <Section title={t('setup.modules.plan.grants')} testId="module-plan-grants">
            <Grants plan={data} />
          </Section>
          {data.capabilities.filter((entry) => entry.kind !== 'route').length === 0 ? null : (
            <Section title={t('setup.modules.plan.capabilities')} testId="module-plan-capabilities">
              <ul className="flex flex-col gap-2 text-sm">
                {data.capabilities
                  .filter((entry) => entry.kind !== 'route')
                  .map((entry) => (
                    <Capability key={`${shown(entry.kind)} ${shown(entry.key ?? entry.port)}`} entry={entry} />
                  ))}
              </ul>
            </Section>
          )}
          {data.egress.length === 0 ? null : (
            <Section title={t('setup.modules.plan.egress')} testId="module-plan-egress">
              <Lines items={data.egress} />
            </Section>
          )}
          {data.credentials.length === 0 ? null : (
            <Section title={t('setup.modules.plan.credentials')} testId="module-plan-credentials">
              <ul className="flex flex-col gap-1 text-sm">
                {data.credentials.map((entry) => (
                  <li key={shown(entry.key)} className="flex flex-wrap items-center gap-2">
                    <span className="font-mono">{shown(entry.key)}</span>
                    <span>{shown(entry.type)}</span>
                    {entry.present === false ? (
                      <Badge tone="warning">{t('setup.modules.plan.credentialMissing')}</Badge>
                    ) : null}
                  </li>
                ))}
              </ul>
            </Section>
          )}
          {data.requires.length === 0 ? null : (
            <Section title={t('setup.modules.plan.requires')} testId="module-plan-requires">
              <ul className="flex flex-col gap-1 text-sm">
                {data.requires.map((entry) => (
                  <li key={shown(entry.port)} className="flex flex-wrap items-center gap-2">
                    <span className="font-mono">
                      {shown(entry.port)} v{shown(entry.version)}
                    </span>
                    {entry.provider === null ? (
                      <Badge tone={entry.optional === true ? 'neutral' : 'danger'}>
                        {t('setup.modules.plan.portUnavailable')}
                      </Badge>
                    ) : (
                      <span>{shown(entry.provider)}</span>
                    )}
                    {str(entry.description) === null ? null : (
                      <span className="text-muted-fg">{shown(entry.description)}</span>
                    )}
                  </li>
                ))}
              </ul>
            </Section>
          )}
          {data.capabilities.filter((entry) => entry.kind === 'route').length === 0 ? null : (
            <Section title={t('setup.modules.plan.routes')} testId="module-plan-routes">
              <ul className="flex flex-col gap-2 text-sm">
                {data.capabilities
                  .filter((entry) => entry.kind === 'route')
                  .map((entry) => (
                    <Capability key={shown(entry.key)} entry={entry} />
                  ))}
              </ul>
            </Section>
          )}
          {ui === null ? null : (
            <Section title={t('setup.modules.plan.ui')} testId="module-plan-ui">
              <div className="flex flex-col gap-1 text-sm">
                <span>
                  <Badge tone={ui.runs === 'same-origin' ? 'warning' : 'neutral'}>{shown(ui.runs)}</Badge>
                </span>
                {objects(ui.components).map((component) => (
                  <span key={shown(component.key)} className="font-mono">
                    {shown(component.key)} {strings(component.placements).join(', ')}
                  </span>
                ))}
                {uiDisclosure === null ? null : <p>{uiDisclosure}</p>}
              </div>
            </Section>
          )}
          {data.widened.length === 0 ? null : (
            <Section title={t('setup.modules.plan.widened')} testId="module-plan-widened">
              <div className="rounded border border-warning p-2">
                <Lines items={data.widened.map(widenedLine)} />
              </div>
            </Section>
          )}
          {data.settings.length === 0 ? null : (
            <Section title={t('setup.modules.plan.settings')} testId="module-plan-settings">
              <ul className="flex flex-col gap-1 text-sm">
                {data.settings.map((entry) => (
                  <li key={shown(entry.key)} className="flex flex-wrap items-center gap-2">
                    <span className="font-mono">{shown(entry.key)}</span>
                    <span>{str(entry.displayName) ?? ''}</span>
                    <span className="font-mono text-muted-fg">
                      {shown(entry.set === true ? entry.value : entry.default)}
                    </span>
                    {entry.dropped === true ? (
                      <Badge tone="warning">{t('setup.modules.plan.settingDropped')}</Badge>
                    ) : null}
                  </li>
                ))}
              </ul>
            </Section>
          )}
          <Section title={t('setup.modules.plan.package')} testId="module-plan-package">
            <PackageSection plan={data} />
          </Section>
          {destructive.length === 0 ? null : (
            <Section title={t('setup.modules.plan.destructive')} testId="module-plan-destructive">
              <Lines items={destructive.map(stepLine)} />
            </Section>
          )}
          {result === null ? null : (
            <p role="status" className="text-sm">
              {result}
            </p>
          )}
          {data.empty || !mayApply ? null : (
            <div>
              <Button testId="module-plan-review" disabled={!reviewable(data, blockers)} onClick={review}>
                {reviewLabel}
              </Button>
            </div>
          )}
          <Dialog
            open={open}
            onOpenChange={(next) => {
              if (!next && !busy) {
                setDialog(null);
              }
            }}
            title={t('setup.modules.consent.title')}
            description={t('setup.modules.consent.description')}
            testId="consent-dialog"
            footer={
              <>
                <Button variant="secondary" testId="consent-cancel" disabled={busy} onClick={() => setDialog(null)}>
                  {t('ui.dialog.cancel')}
                </Button>
                <Button
                  testId="consent-confirm"
                  variant={operation === 'uninstall' ? 'danger' : 'primary'}
                  disabled={busy || !accepted || (destructive.length > 0 && !allowed)}
                  onClick={() => void confirm(data)}
                >
                  {reviewLabel}
                </Button>
              </>
            }
          >
            <p data-testid="consent-target" className="break-words font-medium font-mono text-fg text-sm">
              {targetLine}
            </p>
            <div className="flex max-h-[50vh] flex-col gap-3 overflow-y-auto text-sm">
              <Section title={t('setup.modules.plan.grants')}>
                <Grants plan={data} />
              </Section>
              {data.egress.length === 0 ? null : (
                <Section title={t('setup.modules.plan.egress')}>
                  <Lines items={data.egress} />
                </Section>
              )}
              {data.widened.length === 0 ? null : (
                <Section title={t('setup.modules.plan.widened')}>
                  <Lines items={data.widened.map(widenedLine)} />
                </Section>
              )}
              {uiDisclosure === null ? null : <p>{uiDisclosure}</p>}
              {destructive.length === 0 ? null : (
                <Section title={t('setup.modules.plan.destructive')}>
                  <Lines items={destructive.map(stepLine)} />
                  <div className="mt-2 flex items-center gap-2">
                    <Checkbox
                      id={allowId}
                      testId="consent-allow-destructive"
                      checked={allowed}
                      onCheckedChange={(value) => setAllowed(value === true)}
                    />
                    <Label htmlFor={allowId}>{t('setup.modules.consent.allowDestructive')}</Label>
                  </div>
                </Section>
              )}
            </div>
            <div className="flex items-center gap-2">
              <Checkbox
                id={acceptId}
                testId="consent-accept"
                checked={accepted}
                onCheckedChange={(value) => setAccepted(value === true)}
              />
              <Label htmlFor={acceptId}>{t('setup.modules.consent.accept')}</Label>
            </div>
            {refusal === null ? null : (
              <ErrorMessage testId="consent-error" title={t('setup.modules.plan.applyFailed')} detail={refusal} />
            )}
          </Dialog>
        </>
      )}
    </div>
  );
}
