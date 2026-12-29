// The designer's Settings tab (kn-dev spec p3/13 C10, C18, C19): the flow's attributes besides its
// definition, the trigger from its type's `configSchema`, and the flow's schedules.
import { type FormSchema, JsonSchemaForm } from '@kn/blocks';
import { fetchAllPages } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { useNavigation } from '@kn/shell-api';
import {
  Badge,
  Button,
  Checkbox,
  ErrorMessage,
  Field,
  Input,
  Label,
  NativeSelect,
  Section,
  Textarea,
  useT,
} from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useId, useState } from 'react';
import { FLOW_RUN_JOB_TYPE, SCHEDULED_JOBS, USERS } from '../../api.ts';
import { isObject, type JsonObject } from './document.ts';
import { JobRunList } from './JobRuns.tsx';
import { JsonField } from './JsonField.tsx';
import { detailOf, objectOr, type Row, STEP_LOGGING, type TriggerType, when } from './model.ts';
import { recordCollectionOf } from './paths.ts';
import { attributeMessage, type Problem } from './problems.ts';

const PROPERTY_TYPES = ['string', 'number', 'integer', 'boolean', 'object', 'array'] as const;

/** The tenant's active users' emails, for a run-as picker (C10). */
function useUserEmails(): readonly string[] {
  const api = useApi();
  const users = useQuery({
    queryKey: ['flow-designer', 'run-as-users'],
    queryFn: async ({ signal }) =>
      (
        await fetchAllPages<Row<{ readonly email?: string }>>(
          api,
          `/api/${USERS}`,
          { 'filter[status]': 'ACTIVE', [`fields[${USERS}]`]: 'email', sort: 'email', 'page[size]': '100' },
          { signal },
        )
      ).flatMap((row) => (typeof row.attributes.email === 'string' ? [row.attributes.email] : [])),
    staleTime: 60_000,
  });
  return users.data ?? [];
}

export function RunAsInput({
  id,
  value,
  onChange,
  error,
}: {
  readonly id: string;
  readonly value: string;
  readonly onChange: (value: string) => void;
  readonly error?: string | undefined;
}): ReactNode {
  const t = useT();
  const emails = useUserEmails();
  const listId = `${useId()}-users`;
  return (
    <Field id={id} label={t('core.flows.runAs')} description={t('core.flows.runAsHint')} error={error}>
      {(aria) => (
        <>
          <Input
            {...aria}
            list={listId}
            type="email"
            autoComplete="off"
            value={value}
            onChange={(event) => onChange(event.target.value)}
          />
          <datalist id={listId}>
            {emails.map((email) => (
              <option key={email} value={email} />
            ))}
          </datalist>
        </>
      )}
    </Field>
  );
}

interface PropertyRow {
  readonly name: string;
  readonly type: string;
  readonly required: boolean;
  readonly description: string;
  readonly enumText: string;
  /** A property this table cannot show: kept as it is. */
  readonly deep: JsonObject | null;
}

function rowsOf(schema: unknown): readonly PropertyRow[] {
  const object = objectOr(schema);
  const required = Array.isArray(object.required) ? (object.required as readonly unknown[]) : [];
  return Object.entries(objectOr(object.properties)).map(([name, raw]) => {
    const property = objectOr(raw);
    const type = typeof property.type === 'string' ? property.type : 'object';
    const flat = Object.keys(property).every((key) => ['type', 'title', 'description', 'enum'].includes(key));
    return {
      name,
      type,
      required: required.includes(name),
      description: typeof property.description === 'string' ? property.description : '',
      enumText: Array.isArray(property.enum) ? property.enum.join(', ') : '',
      deep: flat && type !== 'object' && type !== 'array' ? null : property,
    };
  });
}

function schemaOf(rows: readonly PropertyRow[], previous: unknown): JsonObject | undefined {
  if (rows.length === 0) return undefined;
  const properties = Object.fromEntries(
    rows.map((row) => {
      if (row.deep !== null) return [row.name, row.deep];
      const options = row.enumText
        .split(',')
        .map((item) => item.trim())
        .filter((item) => item !== '');
      return [
        row.name,
        {
          ...objectOr(objectOr(objectOr(previous).properties)[row.name]),
          type: row.type,
          ...(row.description === '' ? { description: undefined } : { description: row.description }),
          ...(row.type === 'string' && options.length > 0 ? { enum: options } : { enum: undefined }),
        },
      ];
    }),
  );
  const required = rows.filter((row) => row.required).map((row) => row.name);
  return {
    ...objectOr(previous),
    type: 'object',
    properties: JSON.parse(JSON.stringify(properties)) as JsonObject,
    ...(required.length === 0 ? { required: undefined } : { required }),
  };
}

/** The input schema as a table of top-level properties (C10); a deeper one is JSON in place. */
function InputSchemaTable({
  value,
  onChange,
  error,
}: {
  readonly value: unknown;
  readonly onChange: (value: JsonObject | undefined, typing?: string) => void;
  readonly error?: string | undefined;
}): ReactNode {
  const t = useT();
  const rows = rowsOf(value);
  const write = (next: readonly PropertyRow[], typing?: string) => {
    const schema = schemaOf(next, value);
    onChange(schema === undefined ? undefined : (JSON.parse(JSON.stringify(schema)) as JsonObject), typing);
  };
  const set = (index: number, patch: Partial<PropertyRow>, typing?: string) =>
    write(
      rows.map((row, place) => (place === index ? { ...row, ...patch } : row)),
      typing,
    );
  return (
    <fieldset className="grid gap-2" data-testid="flow-input-schema">
      <legend className="font-medium text-sm">{t('core.flows.inputSchema')}</legend>
      {error === undefined ? null : (
        <p role="alert" className="text-danger text-sm">
          {error}
        </p>
      )}
      {rows.length === 0 ? <p className="text-muted-fg text-sm">{t('core.flows.noInputs')}</p> : null}
      {rows.map((row, index) => {
        const id = `flow-input-${index}`;
        return (
          <div className="grid gap-2 rounded-md border border-border p-2 md:grid-cols-5" key={id}>
            <Field id={`${id}-name`} label={t('core.flows.propertyName')}>
              {(aria) => (
                <Input
                  {...aria}
                  value={row.name}
                  onChange={(event) => set(index, { name: event.target.value }, `${id}-name`)}
                />
              )}
            </Field>
            {row.deep === null ? (
              <>
                <Field id={`${id}-type`} label={t('core.flows.propertyType')}>
                  {(aria) => (
                    <NativeSelect
                      {...aria}
                      value={row.type}
                      onChange={(event) => set(index, { type: event.target.value })}
                    >
                      {PROPERTY_TYPES.map((type) => (
                        <option key={type} value={type}>
                          {type}
                        </option>
                      ))}
                    </NativeSelect>
                  )}
                </Field>
                <Field id={`${id}-description`} label={t('core.flows.propertyDescription')}>
                  {(aria) => (
                    <Input
                      {...aria}
                      value={row.description}
                      onChange={(event) => set(index, { description: event.target.value }, `${id}-description`)}
                    />
                  )}
                </Field>
                <Field id={`${id}-enum`} label={t('core.flows.propertyEnum')}>
                  {(aria) => (
                    <Input
                      {...aria}
                      disabled={row.type !== 'string'}
                      value={row.enumText}
                      onChange={(event) => set(index, { enumText: event.target.value }, `${id}-enum`)}
                    />
                  )}
                </Field>
              </>
            ) : (
              <div className="md:col-span-3">
                <JsonField
                  id={`${id}-schema`}
                  label={t('core.flows.propertySchema')}
                  value={row.deep}
                  onChange={(next) => set(index, { deep: isObject(next) ? next : {} }, `${id}-schema`)}
                />
              </div>
            )}
            <div className="flex items-end gap-2">
              <Checkbox
                id={`${id}-required`}
                checked={row.required}
                onCheckedChange={(checked) => set(index, { required: checked === true })}
              />
              <Label htmlFor={`${id}-required`}>{t('core.flows.propertyRequired')}</Label>
              <Button
                type="button"
                size="sm"
                variant="secondary"
                onClick={() => write(rows.filter((_, place) => place !== index))}
              >
                {t('core.flows.removeProperty')}
              </Button>
            </div>
          </div>
        );
      })}
      <div>
        <Button
          type="button"
          size="sm"
          variant="secondary"
          onClick={() =>
            write([
              ...rows,
              {
                name: `input${rows.length + 1}`,
                type: 'string',
                required: false,
                description: '',
                enumText: '',
                deep: null,
              },
            ])
          }
        >
          {t('core.flows.addProperty')}
        </Button>
      </div>
    </fieldset>
  );
}

interface ScheduledJob {
  readonly name: string;
  readonly cron?: string | null;
  readonly timeZone?: string | null;
  readonly active?: boolean | null;
  readonly nextRunAt?: string | null;
  readonly lastStatus?: string | null;
  readonly parameters?: unknown;
}

/** A schedule's name: the flow's name and a time stamp, within the job name grammar. */
const scheduleName = (flow: string): string => `${flow.slice(0, 50)}-${Date.now().toString(36)}`.slice(0, 63);

/** The flow's schedules (C18): `flow.run` jobs whose `parameters.flow` names it, and an inline add. */
function Schedules({
  flow,
  hasInputs,
  flowRunRoute,
  scheduledJobRoute,
}: {
  readonly flow: string;
  readonly hasInputs: boolean;
  readonly flowRunRoute: string | undefined;
  readonly scheduledJobRoute: string | undefined;
}): ReactNode {
  const t = useT();
  const api = useApi();
  const navigation = useNavigation();
  const [adding, setAdding] = useState(false);
  const [cron, setCron] = useState('');
  const [timeZone, setTimeZone] = useState('UTC');
  const [runAs, setRunAs] = useState('');
  const [input, setInput] = useState<unknown>(undefined);
  const [active, setActive] = useState(true);
  const [busy, setBusy] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const jobs = useQuery({
    queryKey: ['flow-designer', 'schedules', flow],
    queryFn: async ({ signal }) =>
      (
        await fetchAllPages<Row<ScheduledJob>>(
          api,
          `/api/${SCHEDULED_JOBS}`,
          { 'filter[jobType]': FLOW_RUN_JOB_TYPE, sort: 'name', 'page[size]': '100' },
          { signal },
        )
      ).filter((job) => objectOr(job.attributes.parameters).flow === flow),
  });
  const save = async () => {
    setBusy(true);
    setRefusal(null);
    try {
      await api.post(`/api/${SCHEDULED_JOBS}`, {
        data: {
          type: SCHEDULED_JOBS,
          attributes: {
            name: scheduleName(flow),
            jobType: FLOW_RUN_JOB_TYPE,
            parameters: { flow, ...(input === undefined ? {} : { input }) },
            cron,
            timeZone,
            active,
            ...(runAs.trim() === '' ? {} : { runAs: runAs.trim() }),
          },
        },
      });
      setAdding(false);
      setCron('');
      setInput(undefined);
      await jobs.refetch();
    } catch (error) {
      setRefusal(detailOf(error));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Section title={t('core.flows.schedules')}>
      <div className="grid gap-3" data-testid="flow-schedules">
        {jobs.isError ? (
          <ErrorMessage title={t('core.flows.schedulesError')} onRetry={() => void jobs.refetch()} />
        ) : null}
        {(jobs.data ?? []).map((job) => (
          <div
            className="grid gap-2 rounded-md border border-border p-3"
            data-testid="flow-schedule"
            data-id={job.id}
            key={job.id}
          >
            <div className="flex flex-wrap items-center gap-3 text-sm">
              <span className="font-mono">{job.attributes.cron ?? ''}</span>
              <span>{job.attributes.timeZone ?? ''}</span>
              <Badge>{job.attributes.active === false ? t('core.flows.paused') : t('core.flows.scheduleActive')}</Badge>
              <span>
                {t('core.flows.nextRun', {
                  at:
                    when(job.attributes.nextRunAt) === ''
                      ? t('core.flows.notScheduled')
                      : when(job.attributes.nextRunAt),
                })}
              </span>
              {job.attributes.lastStatus === null || job.attributes.lastStatus === undefined ? null : (
                <span>{t('core.flows.lastStatus', { status: job.attributes.lastStatus })}</span>
              )}
              {scheduledJobRoute !== undefined && navigation.has(scheduledJobRoute) ? (
                <a className="underline" href={navigation.href(scheduledJobRoute, { id: job.id })}>
                  {t('core.flows.editSchedule')}
                </a>
              ) : null}
            </div>
            <JobRunList
              scheduledJob={job.id}
              pageSize={5}
              flowRunRoute={flowRunRoute}
              title={t('core.flows.scheduleRuns')}
            />
          </div>
        ))}
        {adding ? (
          <div className="grid gap-2 rounded-md border border-border p-3">
            <Field id="flow-schedule-cron" label={t('core.flows.cron')} description={t('core.flows.cronHint')}>
              {(aria) => <Input {...aria} value={cron} onChange={(event) => setCron(event.target.value)} />}
            </Field>
            <Field id="flow-schedule-time-zone" label={t('core.flows.timeZone')}>
              {(aria) => <Input {...aria} value={timeZone} onChange={(event) => setTimeZone(event.target.value)} />}
            </Field>
            <RunAsInput id="flow-schedule-run-as" value={runAs} onChange={setRunAs} />
            {hasInputs ? (
              <JsonField
                id="flow-schedule-input"
                label={t('core.flows.scheduleInput')}
                value={input}
                onChange={setInput}
              />
            ) : null}
            <div className="flex items-center gap-2">
              <Checkbox
                id="flow-schedule-active"
                checked={active}
                onCheckedChange={(checked) => setActive(checked === true)}
              />
              <Label htmlFor="flow-schedule-active">{t('core.flows.scheduleActive')}</Label>
            </div>
            {refusal === null ? null : (
              <p role="alert" className="text-danger text-sm">
                {refusal}
              </p>
            )}
            <div className="flex gap-2">
              <Button
                type="button"
                disabled={busy || cron.trim() === ''}
                testId="flow-schedule-save"
                onClick={() => void save()}
              >
                {t('core.flows.saveSchedule')}
              </Button>
              <Button type="button" variant="secondary" onClick={() => setAdding(false)}>
                {t('core.flows.cancel')}
              </Button>
            </div>
          </div>
        ) : (
          <div>
            <Button type="button" variant="secondary" testId="flow-schedule-add" onClick={() => setAdding(true)}>
              {t('core.flows.addSchedule')}
            </Button>
          </div>
        )}
      </div>
    </Section>
  );
}

export interface SettingsProps {
  readonly attributes: JsonObject;
  readonly savedName: string;
  readonly saved: boolean;
  readonly triggerTypes: readonly TriggerType[];
  readonly problems: readonly Problem[];
  readonly flowRunRoute: string | undefined;
  readonly scheduledJobRoute: string | undefined;
  readonly onChange: (name: string, value: unknown, typing?: string) => void;
}

export function Settings({
  attributes,
  savedName,
  saved,
  triggerTypes,
  problems,
  flowRunRoute,
  scheduledJobRoute,
  onChange,
}: SettingsProps): ReactNode {
  const t = useT();
  const trigger = objectOr(attributes.trigger);
  const triggerKey = typeof trigger.type === 'string' ? trigger.type : '';
  const triggerType = triggerTypes.find((type) => type.key === triggerKey);
  const inputAllowed = triggerType?.inputSchemaAllowed !== false;
  const runAs = typeof attributes.runAs === 'string' ? attributes.runAs : '';
  const showRunAs = triggerType?.requiresRunAs === true || runAs !== '';
  const errorOf = (name: string) => attributeMessage(problems, name);
  const textField = (name: string, label: string, multiline = false) => (
    <Field id={`flow-settings-${name}`} label={label} error={errorOf(name)}>
      {(aria) =>
        multiline ? (
          <Textarea
            {...aria}
            rows={3}
            value={typeof attributes[name] === 'string' ? (attributes[name] as string) : ''}
            onChange={(event) => onChange(name, event.target.value === '' ? undefined : event.target.value, name)}
          />
        ) : (
          <Input
            {...aria}
            value={typeof attributes[name] === 'string' ? (attributes[name] as string) : ''}
            onChange={(event) => onChange(name, event.target.value === '' ? undefined : event.target.value, name)}
          />
        )
      }
    </Field>
  );
  const numberField = (name: string, label: string) => (
    <Field id={`flow-settings-${name}`} label={label} error={errorOf(name)}>
      {(aria) => (
        <Input
          {...aria}
          inputMode="numeric"
          value={typeof attributes[name] === 'number' ? String(attributes[name]) : ''}
          onChange={(event) => {
            const raw = event.target.value.trim();
            onChange(name, raw === '' ? undefined : Number.isFinite(Number(raw)) ? Number(raw) : raw, name);
          }}
        />
      )}
    </Field>
  );
  const webhookUrl = attributes.webhookUrl;
  return (
    <div className="grid gap-4" data-testid="flow-settings">
      <Section title={t('core.flows.general')}>
        <div className="grid gap-3">
          {textField('displayName', t('core.flows.displayName'))}
          {textField('description', t('core.flows.description'), true)}
          <Field id="flow-settings-stepLogging" label={t('core.flows.stepLogging')} error={errorOf('stepLogging')}>
            {(aria) => (
              <NativeSelect
                {...aria}
                value={typeof attributes.stepLogging === 'string' ? attributes.stepLogging : 'full'}
                onChange={(event) => onChange('stepLogging', event.target.value)}
              >
                {STEP_LOGGING.map((value) => (
                  <option key={value} value={value}>
                    {t(`core.flows.stepLogging.${value}`)}
                  </option>
                ))}
              </NativeSelect>
            )}
          </Field>
          {numberField('timeoutSeconds', t('core.flows.flowTimeout'))}
          {numberField('retentionDays', t('core.flows.retentionDays'))}
        </div>
      </Section>
      <Section title={t('core.flows.trigger')}>
        <div className="grid gap-3">
          <Field id="flow-settings-trigger" label={t('core.flows.triggerType')} error={errorOf('trigger')}>
            {(aria) => (
              <NativeSelect
                {...aria}
                value={triggerKey}
                onChange={(event) => onChange('trigger', { type: event.target.value, config: {} })}
              >
                {triggerTypes.some((type) => type.key === triggerKey) ? null : (
                  <option value={triggerKey}>{triggerKey}</option>
                )}
                {triggerTypes.map((type) => (
                  <option key={type.key} value={type.key}>
                    {type.displayName}
                  </option>
                ))}
              </NativeSelect>
            )}
          </Field>
          {isObject(triggerType?.configSchema) && isObject(triggerType.configSchema.properties) ? (
            <JsonSchemaForm
              schema={triggerType.configSchema as FormSchema}
              value={objectOr(trigger.config)}
              idPrefix="flow-trigger-config"
              formula={{
                collection: recordCollectionOf(trigger, triggerType.runState) ?? undefined,
                usedBy: 'flow-condition',
              }}
              onChange={(config) => onChange('trigger', { ...trigger, config }, 'trigger-config')}
            />
          ) : null}
          {showRunAs ? (
            <RunAsInput
              id="flow-settings-runAs"
              value={runAs}
              error={errorOf('runAs')}
              onChange={(value) => onChange('runAs', value === '' ? undefined : value, 'runAs')}
            />
          ) : null}
          {typeof webhookUrl === 'string' ? (
            <div className="flex items-center gap-2 text-sm">
              <code className="break-all">{webhookUrl}</code>
              <Button
                type="button"
                size="sm"
                variant="secondary"
                onClick={() => void navigator.clipboard?.writeText(webhookUrl)}
              >
                {t('core.flows.copyUrl')}
              </Button>
            </div>
          ) : null}
          {webhookUrl === null ? <p className="text-muted-fg text-sm">{t('core.flows.noPublicBaseUrl')}</p> : null}
        </div>
      </Section>
      <Section title={t('core.flows.data')}>
        <div className="grid gap-3">
          {inputAllowed ? (
            <InputSchemaTable
              value={attributes.inputSchema}
              error={errorOf('inputSchema')}
              onChange={(value, typing) => onChange('inputSchema', value, typing)}
            />
          ) : (
            <p className="text-muted-fg text-sm">{t('core.flows.inputFromTrigger')}</p>
          )}
          <JsonField
            id="flow-settings-outputSchema"
            label={t('core.flows.outputSchema')}
            value={attributes.outputSchema}
            error={errorOf('outputSchema')}
            onChange={(value) => onChange('outputSchema', value, 'outputSchema')}
          />
        </div>
      </Section>
      {saved ? (
        <Schedules
          flow={savedName}
          hasInputs={isObject(attributes.inputSchema)}
          flowRunRoute={flowRunRoute}
          scheduledJobRoute={scheduledJobRoute}
        />
      ) : null}
    </div>
  );
}
