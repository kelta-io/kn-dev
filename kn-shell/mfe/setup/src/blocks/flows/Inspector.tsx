// The selected state's form (kn-dev spec p3/13 C6–C9, C11, C20). It edits the state in place: a
// member without a control (`comment` aside, `resultSelector`, anything a later schema adds) is
// kept. Every transition is a select, so nothing needs dragging. A task's parameters are the
// generated form over its tool's `inputSchema` (a subflow tool: its flow's), and each field can be
// switched to "from the run": a `.$` key holding a JSONPath, with suggestions.
import { type FormField, type FormSchema, JsonSchemaForm } from '@kn/blocks';
import { Button, Field, Input, NativeSelect, Section, useT } from '@kn/ui';
import { type ReactNode, useEffect, useState } from 'react';
import { ANY_ERROR, errorNamesFor, errorsOf, parseErrors, showErrors } from './catchers.ts';
import {
  addBranch,
  connect,
  disconnect,
  type Handle,
  isObject,
  type JsonObject,
  type Machine,
  type MachinePath,
  moveBranch,
  nameProblem,
  removeBranch,
  statePointer,
  typeOfState,
} from './document.ts';
import { editorOf } from './editors.ts';
import { JsonField } from './JsonField.tsx';
import { PathInput } from './PathInput.tsx';
import {
  type FlowSummary,
  formValue,
  isPathField,
  parameterSchema,
  parametersOf,
  pathOf,
  setFieldMode,
  setPath,
  type Tool,
  withParameters,
  withPathFields,
} from './parameters.ts';

const EXITS = new Set(['task', 'pass', 'wait', 'parallel', 'map']);
const CATCHERS = new Set(['task', 'parallel', 'map']);

export interface InspectorProps {
  readonly definition: JsonObject;
  readonly path: MachinePath;
  readonly machine: Machine;
  readonly name: string;
  readonly tools: readonly Tool[];
  readonly flows: readonly FlowSummary[];
  readonly suggestions: readonly string[];
  /** Field errors of this state by member pointer (`/resultPath`), from the last refused save. */
  readonly errors: Readonly<Record<string, string>>;
  readonly onDefinition: (definition: JsonObject, typing?: string) => void;
  readonly onRename: (to: string) => void;
  readonly onSetStart: () => void;
  readonly onDelete: () => void;
  readonly onOpen: (path: MachinePath) => void;
}

const withState = (definition: JsonObject, path: MachinePath, name: string, state: JsonObject): JsonObject => {
  if (path.length === 0) {
    return { ...definition, states: { ...(definition.states as JsonObject), [name]: state } };
  }
  const [head, ...rest] = path as [string, ...string[]];
  const child = definition[head];
  if (Array.isArray(child)) {
    const index = Number(rest[0]);
    const items = [...child];
    items[index] = withState(items[index] as JsonObject, rest.slice(1), name, state);
    return { ...definition, [head]: items };
  }
  return { ...definition, [head]: withState(child as JsonObject, rest, name, state) };
};

/** `state` with `member` set; `undefined` or '' removes it. */
const withMember = (state: JsonObject, member: string, value: unknown): JsonObject => {
  const { [member]: _old, ...rest } = state;
  return value === undefined || value === '' ? rest : { ...rest, [member]: value };
};

function NameField({
  machine,
  name,
  onRename,
}: {
  readonly machine: Machine;
  readonly name: string;
  readonly onRename: (to: string) => void;
}): ReactNode {
  const t = useT();
  const [value, setValue] = useState(name);
  const [problem, setProblem] = useState<'grammar' | 'taken' | null>(null);
  useEffect(() => {
    setValue(name);
    setProblem(null);
  }, [name]);
  const commit = () => {
    const to = value.trim();
    if (to === name) return;
    const found = nameProblem(machine, to, name);
    setProblem(found);
    if (found === null) onRename(to);
  };
  return (
    <Field
      id="flow-state-name"
      label={t('core.flows.stateName')}
      description={t('core.flows.stateNameHint')}
      error={problem === null ? undefined : t(`core.flows.name.${problem}`)}
    >
      {(aria) => (
        <Input
          {...aria}
          testId="flow-state-name"
          value={value}
          onChange={(event) => setValue(event.target.value)}
          onBlur={commit}
          onKeyDown={(event) => {
            if (event.key === 'Enter') {
              event.preventDefault();
              commit();
            }
          }}
        />
      )}
    </Field>
  );
}

function TextMember({
  id,
  label,
  state,
  member,
  error,
  numeric = false,
  placeholder,
  onState,
  path = false,
  suggestions = [],
  list,
}: {
  readonly id: string;
  readonly label: string;
  readonly state: JsonObject;
  readonly member: string;
  readonly error?: string | undefined;
  readonly numeric?: boolean;
  readonly placeholder?: string | undefined;
  readonly onState: (state: JsonObject, typing: string) => void;
  readonly path?: boolean;
  readonly suggestions?: readonly string[];
  readonly list?: string;
}): ReactNode {
  const raw = state[member];
  const value = raw === undefined || raw === null ? '' : String(raw);
  const write = (next: string) => {
    const parsed = numeric && next.trim() !== '' && Number.isFinite(Number(next)) ? Number(next) : next;
    onState(withMember(state, member, parsed), `${id}`);
  };
  return (
    <Field id={id} label={label} error={error}>
      {(aria) =>
        path ? (
          <PathInput
            id={aria.id}
            value={value}
            onChange={write}
            suggestions={suggestions}
            invalid={error !== undefined}
            describedBy={aria['aria-describedby']}
          />
        ) : (
          <Input
            {...aria}
            value={value}
            inputMode={numeric ? 'numeric' : undefined}
            placeholder={placeholder}
            list={list}
            onChange={(event) => write(event.target.value)}
          />
        )
      }
    </Field>
  );
}

function TargetSelect({
  id,
  label,
  machine,
  self,
  value,
  empty,
  testId,
  onChange,
}: {
  readonly id: string;
  readonly label: string;
  readonly machine: Machine;
  readonly self: string;
  readonly value: string | undefined;
  readonly empty: string;
  readonly testId?: string;
  readonly onChange: (to: string | null) => void;
}): ReactNode {
  const names = Object.keys(machine.states).filter((name) => name !== self);
  return (
    <Field id={id} label={label}>
      {(aria) => (
        <NativeSelect
          {...aria}
          testId={testId}
          value={value ?? ''}
          onChange={(event) => onChange(event.target.value === '' ? null : event.target.value)}
        >
          <option value="">{empty}</option>
          {value !== undefined && !names.includes(value) ? <option value={value}>{value}</option> : null}
          {names.map((name) => (
            <option key={name} value={name}>
              {name}
            </option>
          ))}
        </NativeSelect>
      )}
    </Field>
  );
}

/** The task's parameters: the generated form, each field switchable to a path (C8). */
function Parameters({
  pointer,
  state,
  tool,
  flows,
  suggestions,
  errors,
  onState,
}: {
  readonly pointer: string;
  readonly state: JsonObject;
  readonly tool: Tool | undefined;
  readonly flows: readonly FlowSummary[];
  readonly suggestions: readonly string[];
  readonly errors: Readonly<Record<string, string>>;
  readonly onState: (state: JsonObject, typing?: string) => void;
}): ReactNode {
  const t = useT();
  const schema = parameterSchema(tool, flows);
  const parameters = parametersOf(state);
  const write = (next: JsonObject, typing?: string) => onState(withParameters(state, next), typing);
  if (schema === null || !isObject(schema.properties)) {
    return (
      <JsonField
        id={`${pointer}-parameters`}
        label={t('core.flows.parameters')}
        value={state.parameters}
        onChange={(value) => onState(withMember(state, 'parameters', value), `${pointer}/parameters`)}
      />
    );
  }
  const editor = editorOf(tool);
  const renderField = (field: FormField): ReactNode => {
    const Own = editor?.fields[field.pointer];
    if (Own !== undefined) {
      return (
        <Own
          key={field.pointer}
          label={field.label}
          value={field.value}
          parameters={parameters}
          error={errors[`/parameters${field.pointer}`]}
          onChange={field.onChange}
        />
      );
    }
    // A literal parameter is written in the flow, never read from the run (kn-dev spec p8/42 R3).
    if ((field.schema as JsonObject)['x-kn-literal'] === true) return field.control;
    const fromRun = isPathField(parameters, field.pointer);
    const id = `flow-param${field.pointer.replaceAll('/', '-')}`;
    return (
      <div className="grid gap-1" key={field.pointer}>
        <div className="flex items-end gap-2">
          <div className="min-w-0 flex-1">
            {fromRun ? (
              <div className="grid gap-1">
                <label htmlFor={id} className="font-medium text-sm">
                  {field.label}
                </label>
                <PathInput
                  id={id}
                  value={pathOf(parameters, field.pointer)}
                  suggestions={suggestions}
                  onChange={(path) => write(setPath(parameters, field.pointer, path), id)}
                />
              </div>
            ) : (
              field.control
            )}
          </div>
          <Button
            type="button"
            size="sm"
            variant={fromRun ? 'primary' : 'secondary'}
            aria-pressed={fromRun}
            aria-label={t('core.flows.fromRunFor', { label: field.label })}
            testId={`flow-param-mode-${field.pointer}`}
            onClick={() => write(setFieldMode(parameters, field.pointer, fromRun ? 'value' : 'path'))}
          >
            {t('core.flows.fromRun')}
          </Button>
        </div>
      </div>
    );
  };
  return (
    <fieldset className="grid gap-2">
      <legend className="font-medium text-sm">{t('core.flows.parameters')}</legend>
      <JsonSchemaForm
        schema={schema as FormSchema}
        value={formValue(parameters)}
        idPrefix={`flow-form${pointer.replaceAll('/', '-')}`}
        renderField={renderField}
        onChange={(next) => write(withPathFields(next as JsonObject, parameters), `${pointer}/parameters`)}
      />
    </fieldset>
  );
}

/**
 * A catcher's error names as comma-separated text. The text is kept as typed while it says what the
 * definition holds, so a comma can be typed; a change from elsewhere (undo, a load) replaces it.
 */
function ErrorsField({
  id,
  label,
  names,
  list,
  onChange,
}: {
  readonly id: string;
  readonly label: string;
  readonly names: readonly string[];
  readonly list: string;
  readonly onChange: (names: readonly string[]) => void;
}): ReactNode {
  const shown = showErrors(names);
  const [typed, setTyped] = useState(shown);
  return (
    <Field id={id} label={label}>
      {(aria) => (
        <Input
          {...aria}
          list={list}
          value={showErrors(parseErrors(typed)) === shown ? typed : shown}
          onChange={(event) => {
            setTyped(event.target.value);
            onChange(parseErrors(event.target.value));
          }}
        />
      )}
    </Field>
  );
}

function Catchers({
  pointer,
  state,
  machine,
  self,
  errorNames,
  onState,
  onDefinition,
}: {
  readonly pointer: string;
  readonly state: JsonObject;
  readonly machine: Machine;
  readonly self: string;
  readonly errorNames: string;
  readonly onState: (state: JsonObject, typing?: string) => void;
  readonly onDefinition: (handle: Handle, to: string | null) => void;
}): ReactNode {
  const t = useT();
  const catchers = (Array.isArray(state.catch) ? state.catch : []) as readonly JsonObject[];
  const setCatcher = (index: number, catcher: JsonObject | null, typing?: string) => {
    const next = catchers.flatMap((old, place) => (place !== index ? [old] : catcher === null ? [] : [catcher]));
    onState(withMember(state, 'catch', next.length === 0 ? undefined : next), typing);
  };
  return (
    <fieldset className="grid gap-2">
      <legend className="font-medium text-sm">{t('core.flows.catch')}</legend>
      {catchers.map((catcher, index) => {
        const id = `${pointer}-catch-${index}`;
        return (
          <div className="grid gap-2 rounded-md border border-border p-2" key={index}>
            <ErrorsField
              id={`${id}-errors`}
              label={t('core.flows.catchErrors', { n: index + 1 })}
              names={errorsOf(catcher)}
              list={errorNames}
              onChange={(errorEquals) => setCatcher(index, { ...catcher, errorEquals }, `${id}-errors`)}
            />
            <TargetSelect
              id={`${id}-next`}
              label={t('core.flows.catchNext', { n: index + 1 })}
              machine={machine}
              self={self}
              value={typeof catcher.next === 'string' ? catcher.next : undefined}
              empty={t('core.flows.chooseState')}
              onChange={(to) => onDefinition(`catch:${index}`, to)}
            />
            <Button type="button" size="sm" variant="secondary" onClick={() => setCatcher(index, null)}>
              {t('core.flows.removeCatch', { n: index + 1 })}
            </Button>
          </div>
        );
      })}
      <Button
        type="button"
        size="sm"
        variant="secondary"
        onClick={() => onState(withMember(state, 'catch', [...catchers, { errorEquals: [ANY_ERROR] }]))}
      >
        {t('core.flows.addCatch')}
      </Button>
    </fieldset>
  );
}

function Rules({
  pointer,
  state,
  machine,
  self,
  onState,
  onDefinition,
}: {
  readonly pointer: string;
  readonly state: JsonObject;
  readonly machine: Machine;
  readonly self: string;
  readonly onState: (state: JsonObject, typing?: string) => void;
  readonly onDefinition: (handle: Handle, to: string | null) => void;
}): ReactNode {
  const t = useT();
  const rules = (Array.isArray(state.choices) ? state.choices : []) as readonly JsonObject[];
  const setRules = (next: readonly JsonObject[], typing?: string) => onState({ ...state, choices: next }, typing);
  return (
    <fieldset className="grid gap-2">
      <legend className="font-medium text-sm">{t('core.flows.rules')}</legend>
      {rules.map((rule, index) => {
        const { next, ...condition } = rule;
        const id = `${pointer}-rule-${index}`;
        return (
          <div className="grid gap-2 rounded-md border border-border p-2" key={index}>
            <JsonField
              id={`${id}-condition`}
              label={t('core.flows.rule', { n: index + 1 })}
              value={condition}
              onChange={(value) =>
                setRules(
                  rules.map((old, place) =>
                    place === index
                      ? { ...(isObject(value) ? value : {}), ...(next === undefined ? {} : { next }) }
                      : old,
                  ),
                  `${id}-condition`,
                )
              }
            />
            <TargetSelect
              id={`${id}-next`}
              label={t('core.flows.ruleNext', { n: index + 1 })}
              machine={machine}
              self={self}
              value={typeof next === 'string' ? next : undefined}
              empty={t('core.flows.chooseState')}
              onChange={(to) => onDefinition(`choice:${index}`, to)}
            />
            <Button
              type="button"
              size="sm"
              variant="secondary"
              onClick={() => setRules(rules.filter((_, place) => place !== index))}
            >
              {t('core.flows.removeRule', { n: index + 1 })}
            </Button>
          </div>
        );
      })}
      <Button
        type="button"
        size="sm"
        variant="secondary"
        onClick={() => setRules([...rules, { variable: '$.input', operator: 'eq', value: true }])}
      >
        {t('core.flows.addRule')}
      </Button>
      <TargetSelect
        id={`${pointer}-default`}
        label={t('core.flows.default')}
        machine={machine}
        self={self}
        value={typeof state.default === 'string' ? state.default : undefined}
        empty={t('core.flows.noDefault')}
        onChange={(to) => onDefinition('default', to)}
      />
    </fieldset>
  );
}

export function Inspector({
  definition,
  path,
  machine,
  name,
  tools,
  flows,
  suggestions,
  errors,
  onDefinition,
  onRename,
  onSetStart,
  onDelete,
  onOpen,
}: InspectorProps): ReactNode {
  const t = useT();
  const state = machine.states[name];
  if (state === undefined) return null;
  const type = typeOfState(state);
  const pointer = statePointer(path, name);
  const id = `flow-state${pointer.replaceAll('/', '-')}`;
  const onState = (next: JsonObject, typing?: string) => onDefinition(withState(definition, path, name, next), typing);
  const transition = (handle: Handle, to: string | null) =>
    onDefinition(
      to === null ? disconnect(definition, path, name, handle) : connect(definition, path, name, handle, to),
    );
  const tool = type === 'task' ? tools.find((candidate) => candidate.key === state.tool) : undefined;
  const errorNames = `${id}-error-names`;
  const errorAt = (member: string): string | undefined => errors[member];
  const common = { state, onState, suggestions };
  return (
    <Section title={t('core.flows.inspectorTitle', { name, type: t(`core.flows.type.${type}`) })}>
      <div className="grid gap-3" data-testid="flow-inspector">
        <NameField machine={machine} name={name} onRename={onRename} />
        <div className="flex flex-wrap gap-2">
          <Button
            type="button"
            size="sm"
            variant="secondary"
            disabled={machine.startAt === name}
            testId="flow-state-set-start"
            onClick={onSetStart}
          >
            {t('core.flows.setStart')}
          </Button>
          <Button
            type="button"
            size="sm"
            variant="danger"
            disabled={machine.startAt === name}
            testId="flow-state-delete"
            onClick={onDelete}
          >
            {t('core.flows.deleteState')}
          </Button>
        </div>
        {machine.startAt === name ? <p className="text-muted-fg text-xs">{t('core.flows.startHint')}</p> : null}
        {tool === undefined && type === 'task' ? (
          <p className="text-danger text-sm">{t('core.flows.unknownTool', { tool: String(state.tool ?? '') })}</p>
        ) : null}
        {tool === undefined ? null : (
          <div className="text-sm">
            <p className="font-medium">{tool.displayName}</p>
            {tool.description === null || tool.description === undefined ? null : (
              <p className="text-muted-fg">{tool.description}</p>
            )}
          </div>
        )}
        {type === 'task' ? (
          <Parameters
            pointer={pointer}
            state={state}
            tool={tool}
            flows={flows}
            suggestions={suggestions}
            errors={errors}
            onState={onState}
          />
        ) : null}
        {type === 'pass' ? (
          <>
            <JsonField
              id={`${id}-result`}
              label={t('core.flows.result')}
              value={state.result}
              error={errorAt('/result')}
              onChange={(value) => onState(withMember(state, 'result', value), `${id}-result`)}
            />
            <JsonField
              id={`${id}-parameters`}
              label={t('core.flows.parameters')}
              value={state.parameters}
              error={errorAt('/parameters')}
              onChange={(value) => onState(withMember(state, 'parameters', value), `${id}-parameters`)}
            />
          </>
        ) : null}
        {type === 'wait' ? (
          <>
            <TextMember
              id={`${id}-seconds`}
              label={t('core.flows.seconds')}
              member="seconds"
              numeric
              error={errorAt('/seconds')}
              {...common}
            />
            <TextMember
              id={`${id}-timestamp`}
              label={t('core.flows.timestamp')}
              member="timestamp"
              error={errorAt('/timestamp')}
              {...common}
            />
            <TextMember
              id={`${id}-seconds-path`}
              label={t('core.flows.secondsPath')}
              member="secondsPath"
              path
              error={errorAt('/secondsPath')}
              {...common}
            />
            <TextMember
              id={`${id}-timestamp-path`}
              label={t('core.flows.timestampPath')}
              member="timestampPath"
              path
              error={errorAt('/timestampPath')}
              {...common}
            />
          </>
        ) : null}
        {type === 'fail' ? (
          <>
            <TextMember
              id={`${id}-error`}
              label={t('core.flows.errorName')}
              member="error"
              error={errorAt('/error')}
              {...common}
            />
            <TextMember
              id={`${id}-cause`}
              label={t('core.flows.cause')}
              member="cause"
              error={errorAt('/cause')}
              {...common}
            />
          </>
        ) : null}
        {type === 'choice' ? (
          <Rules
            pointer={pointer}
            state={state}
            machine={machine}
            self={name}
            onState={onState}
            onDefinition={transition}
          />
        ) : null}
        {type === 'parallel' ? (
          <fieldset className="grid gap-2">
            <legend className="font-medium text-sm">{t('core.flows.branches')}</legend>
            {((Array.isArray(state.branches) ? state.branches : []) as readonly unknown[]).map((_, index) => (
              <div className="flex flex-wrap items-center gap-2" key={index}>
                <span className="text-sm">{t('core.flows.branch', { n: index + 1 })}</span>
                <Button
                  type="button"
                  size="sm"
                  variant="secondary"
                  onClick={() => onOpen([...path, 'states', name, 'branches', String(index)])}
                >
                  {t('core.flows.openBranch', { n: index + 1 })}
                </Button>
              </div>
            ))}
            <BranchActions definition={definition} path={path} name={name} state={state} onDefinition={onDefinition} />
          </fieldset>
        ) : null}
        {type === 'map' ? (
          <>
            <TextMember
              id={`${id}-items-path`}
              label={t('core.flows.itemsPath')}
              member="itemsPath"
              path
              error={errorAt('/itemsPath')}
              {...common}
            />
            <TextMember
              id={`${id}-max-concurrency`}
              label={t('core.flows.maxConcurrency')}
              member="maxConcurrency"
              numeric
              error={errorAt('/maxConcurrency')}
              {...common}
            />
            <JsonField
              id={`${id}-item-context`}
              label={t('core.flows.itemContext')}
              value={state.itemContext}
              error={errorAt('/itemContext')}
              onChange={(value) => onState(withMember(state, 'itemContext', value), `${id}-item-context`)}
            />
            <Button
              type="button"
              size="sm"
              variant="secondary"
              onClick={() => onOpen([...path, 'states', name, 'iterator'])}
            >
              {t('core.flows.openIterator')}
            </Button>
          </>
        ) : null}
        {type === 'succeed' || type === 'fail' ? null : (
          <>
            <TextMember
              id={`${id}-input-path`}
              label={t('core.flows.inputPath')}
              member="inputPath"
              path
              error={errorAt('/inputPath')}
              {...common}
            />
            {type === 'choice' ? null : (
              <TextMember
                id={`${id}-result-path`}
                label={t('core.flows.resultPath')}
                member="resultPath"
                path
                error={errorAt('/resultPath')}
                {...common}
              />
            )}
            <TextMember
              id={`${id}-output-path`}
              label={t('core.flows.outputPath')}
              member="outputPath"
              path
              error={errorAt('/outputPath')}
              {...common}
            />
          </>
        )}
        {type === 'task' ? (
          <>
            <TextMember
              id={`${id}-timeout`}
              label={t('core.flows.timeoutSeconds')}
              member="timeoutSeconds"
              numeric
              placeholder={
                tool?.timeoutSeconds === null || tool?.timeoutSeconds === undefined
                  ? undefined
                  : String(tool.timeoutSeconds)
              }
              error={errorAt('/timeoutSeconds')}
              {...common}
            />
            {tool?.maxTimeoutSeconds === null || tool?.maxTimeoutSeconds === undefined ? null : (
              <p className="text-muted-fg text-xs">{t('core.flows.maxTimeout', { seconds: tool.maxTimeoutSeconds })}</p>
            )}
          </>
        ) : null}
        {CATCHERS.has(type) ? (
          <>
            <JsonField
              id={`${id}-retry`}
              label={t('core.flows.retry')}
              description={
                tool?.retry === null || tool?.retry === undefined
                  ? undefined
                  : t('core.flows.toolRetry', { retry: JSON.stringify(tool.retry) })
              }
              value={state.retry}
              error={errorAt('/retry')}
              onChange={(value) => onState(withMember(state, 'retry', value), `${id}-retry`)}
            />
            <datalist id={errorNames}>
              {errorNamesFor(type, tool).map((error) => (
                <option key={error} value={error} />
              ))}
            </datalist>
            <Catchers
              pointer={pointer}
              state={state}
              machine={machine}
              self={name}
              errorNames={errorNames}
              onState={onState}
              onDefinition={transition}
            />
          </>
        ) : null}
        {EXITS.has(type) ? (
          <TargetSelect
            id={`${id}-next`}
            label={t('core.flows.next')}
            machine={machine}
            self={name}
            value={typeof state.next === 'string' ? state.next : undefined}
            empty={t('core.flows.end')}
            testId="flow-state-next"
            onChange={(to) => transition('next', to)}
          />
        ) : null}
        <TextMember id={`${id}-comment`} label={t('core.flows.comment')} member="comment" {...common} />
      </div>
    </Section>
  );
}

function BranchActions({
  definition,
  path,
  name,
  state,
  onDefinition,
}: {
  readonly definition: JsonObject;
  readonly path: MachinePath;
  readonly name: string;
  readonly state: JsonObject;
  readonly onDefinition: (definition: JsonObject) => void;
}): ReactNode {
  const t = useT();
  const count = Array.isArray(state.branches) ? state.branches.length : 0;
  return (
    <div className="grid gap-2">
      {Array.from({ length: count }, (_, index) => (
        <div className="flex flex-wrap gap-2" key={`branch-${index + 1}`}>
          <Button
            type="button"
            size="sm"
            variant="secondary"
            disabled={index === 0}
            onClick={() => onDefinition(moveBranch(definition, path, name, index, -1))}
          >
            {t('core.flows.moveBranchUp', { n: index + 1 })}
          </Button>
          <Button
            type="button"
            size="sm"
            variant="secondary"
            disabled={count === 1}
            onClick={() => onDefinition(removeBranch(definition, path, name, index))}
          >
            {t('core.flows.removeBranch', { n: index + 1 })}
          </Button>
        </div>
      ))}
      <Button
        type="button"
        size="sm"
        variant="secondary"
        onClick={() => onDefinition(addBranch(definition, path, name))}
      >
        {t('core.flows.addBranch')}
      </Button>
    </div>
  );
}
