import type { FormulaEngine } from '@kn/formula';
import {
  type CollectionSchemaField,
  type FormulaCheckRequestResponse,
  type FormulaDefinition,
  type FormulaEnvironmentFieldSchema,
  fieldValue,
  type JsonValue,
  records,
} from '@kn/sdk';
import { useApi, useRecord, useRecords } from '@kn/sdk/react';
import { Button, ErrorMessage, Field, Icon, NativeSelect, useT } from '@kn/ui';
import { type ReactNode, useEffect, useId, useMemo, useRef, useState } from 'react';
import { BlockError } from '../BlockError.tsx';
import { formulaSchema } from '../clientRules.ts';
import { useBlocks } from '../context.tsx';
import { BinderPopover } from '../field-binder/BinderPopover.tsx';
import { FieldPicker } from '../field-binder/FieldPicker.tsx';
import { type Accept, type FieldSet, resolvePath } from '../field-binder/model.ts';
import { type FieldSample, sampleValue } from '../field-binder/sample.ts';
import { useDefinitions } from '../field-binder/useFields.ts';
import { useRenderers } from '../hooks.ts';
import { isCheck } from './check-response.ts';
import { type ExpressionHandle, ExpressionInput } from './ExpressionInput.tsx';
import { type FormulaFunction, functionsFor, signatureOf } from './functions.ts';
import {
  type FormulaSurface,
  type FormulaUsedBy,
  keepsValue,
  RELATED_DEPTH_SETTING,
  relatedHops,
  relatedPaths,
} from './surfaces.ts';

export type FormulaCheck = FormulaCheckRequestResponse['data']['attributes'];
type Preview = NonNullable<FormulaCheck['preview']>;
const EMPTY_VALUES: Readonly<Record<string, never>> = Object.freeze({});
const NO_COMPUTED: readonly string[] = Object.freeze([]);
/** A check goes out this long after the last keystroke (R19). */
export const CHECK_AFTER_MS = 500;
/** The name of a collection that has none yet: its draft's fields are the only ones there are. */
const DRAFT = '';

export interface FormulaEditorProps {
  readonly collectionId?: string;
  /** The collection's name, where the caller knows it: the offered fields, and the id when that is absent. */
  readonly collection?: string | undefined;
  readonly fieldId?: string;
  readonly value: FormulaDefinition;
  readonly onChange: (value: FormulaDefinition) => void;
  /**
   * Collection metadata; keep this immutable between metadata revisions. Absent: the served
   * definition's, for a caller that names a saved collection.
   */
  readonly fieldSchema?: FormulaEnvironmentFieldSchema | undefined;
  /** Explicit caller samples only. The editor never fetches a record. */
  readonly sampleValues?: Readonly<Record<string, JsonValue>>;
  /** Computed names from collection metadata; their dependency previews belong to Core. */
  readonly computedFields?: readonly string[];
  /** The return type is the caller's: the select shows it and cannot change it. */
  readonly returnTypeFixed?: boolean;
  /** The surface the formula is for (kn-dev spec p8/40 R53): what the check answers as. */
  readonly usedBy?: FormulaSurface | undefined;
  /** The words of `fieldSchema`'s names, where they differ from the names. */
  readonly fieldLabels?: Readonly<Record<string, string>> | undefined;
  /** `report-value` only: what its own check says of the formula, in the caller's language. */
  readonly problems?: readonly string[] | undefined;
  /** The surface stores no return type: the check's own is taken, and there is no select. */
  readonly returnTypeInferred?: boolean | undefined;
  /** A record the surface already holds: the check's sample values and the tree's. */
  readonly sample?: FieldSample | undefined;
  /** `side` keeps the field tree beside the expression, for a wide dialog. */
  readonly layout?: 'stacked' | 'side' | undefined;
  /** The last answer, or null while the text differs from what was checked (code only). */
  readonly onCheck?: ((check: FormulaCheck | null) => void) | undefined;
  /** The host needs an expression: its label says so (kn-dev spec p8/43 R26). An optional one does not. */
  readonly required?: boolean | undefined;
  readonly disabled?: boolean;
  readonly testId?: string;
}

/**
 * Without `CUSTOMIZE_APPLICATION` there is no formula entry at all (R19): the check would refuse. A
 * report's calculated value is judged by `report-checks`, which asks for no such permission (kn-dev
 * spec p11/04 R15).
 */
export function FormulaEditor({ usedBy, ...props }: FormulaEditorProps): ReactNode {
  const { permissions } = useBlocks();
  if (usedBy === 'report-value') return <ValueEditor {...props} />;
  return permissions.systemPermissions.CUSTOMIZE_APPLICATION === true ? <Editor {...props} usedBy={usedBy} /> : null;
}

/** A schema's names as the fields of a collection that has no name yet. */
function draftFields(
  schema: FormulaEnvironmentFieldSchema | undefined,
  labels: Readonly<Record<string, string>> = {},
): FieldSet {
  return {
    collection: DRAFT,
    fields: Object.entries(schema ?? {}).map(
      ([name, { type }]): CollectionSchemaField => ({
        name,
        displayName: labels[name] ?? null,
        type,
        required: false,
        unique: false,
        immutable: false,
        isRelationship: false,
        description: null,
        systemMaintained: false,
      }),
    ),
  };
}

const NO_PATHS: Accept = { hops: 0, linkPaths: false };

/** A formula over the values a report already has: its names are theirs, and its check is the caller's. */
function ValueEditor({
  value,
  onChange,
  fieldSchema,
  fieldLabels,
  problems = [],
  required = false,
  disabled = false,
  testId = 'formula-editor',
}: Omit<FormulaEditorProps, 'usedBy'>): ReactNode {
  const t = useT();
  const id = useId();
  const expression = useRef<ExpressionHandle>(null);
  const [picking, setPicking] = useState<'fields' | 'functions' | null>(null);
  const draft = useMemo(() => draftFields(fieldSchema, fieldLabels), [fieldSchema, fieldLabels]);
  const definitions = useMemo(() => new Map([[DRAFT, draft]]), [draft]);
  const functions = useMemo(() => functionsFor('report-value'), []);
  return (
    <section data-testid={testId} className="flex min-w-0 flex-col gap-3">
      <Field
        id={`${id}-expression`}
        label={t('blocks.formula.expression')}
        error={problems.join(' ')}
        required={required}
      >
        {(aria) => (
          <ExpressionInput
            id={id}
            aria={aria}
            handle={expression}
            value={value.expression}
            onChange={(text) => onChange({ ...value, expression: text })}
            problems={[]}
            functions={functions}
            root={DRAFT}
            definitions={definitions}
            accept={NO_PATHS}
            onUse={() => undefined}
            onNeeds={() => undefined}
            disabled={disabled}
            invalid={problems.length > 0}
            describedBy={aria['aria-describedby']}
          />
        )}
      </Field>
      <div className="flex flex-wrap items-center gap-2">
        <BinderPopover
          label={t('blocks.fieldBinder.insertField')}
          open={picking === 'fields'}
          onOpenChange={(next) => setPicking(next ? 'fields' : null)}
          trigger={(toggle) => (
            <Button
              type="button"
              size="sm"
              variant="secondary"
              disabled={disabled}
              testId="formula-insert-field"
              onClick={toggle}
            >
              <Icon name="plus" />
              {t('blocks.fieldBinder.insertField')}
            </Button>
          )}
        >
          <FieldPicker
            collection={DRAFT}
            fields={draft.fields}
            accept={NO_PATHS}
            autoFocus
            onPick={(name) => {
              setPicking(null);
              requestAnimationFrame(() => expression.current?.insert(name));
            }}
          />
        </BinderPopover>
        <FunctionPicker
          functions={functions}
          open={picking === 'functions'}
          onOpenChange={(next) => setPicking(next ? 'functions' : null)}
          onPick={(entry) => {
            setPicking(null);
            requestAnimationFrame(() => expression.current?.insertFunction(entry));
          }}
          disabled={disabled}
        />
      </div>
    </section>
  );
}

function FunctionPicker({
  functions,
  open,
  onOpenChange,
  onPick,
  disabled,
}: {
  readonly functions: readonly FormulaFunction[];
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly onPick: (entry: FormulaFunction) => void;
  readonly disabled: boolean;
}): ReactNode {
  const t = useT();
  return (
    <BinderPopover
      label={t('blocks.fieldBinder.functionsTitle')}
      open={open}
      onOpenChange={onOpenChange}
      trigger={(toggle) => (
        <Button
          type="button"
          size="sm"
          variant="secondary"
          disabled={disabled}
          testId="formula-insert-function"
          onClick={toggle}
        >
          <Icon name="square-function" />
          {t('blocks.fieldBinder.functionsTitle')}
        </Button>
      )}
    >
      <FunctionList functions={functions} onPick={onPick} />
    </BinderPopover>
  );
}

/** Only a mismatch with a return type the surface does not store. */
const onlyReturnType = (check: FormulaCheck): boolean =>
  !check.valid && check.diagnostics.length > 0 && check.diagnostics.every(({ code }) => code === 'RETURN_TYPE');

/** Server checks are authoritative; WASM is loaded only for explicit scalar preview. */
function Editor({
  collectionId: givenId,
  collection: givenName,
  fieldId,
  value,
  onChange,
  fieldSchema: givenSchema,
  sampleValues = EMPTY_VALUES,
  computedFields: givenComputed,
  returnTypeFixed = false,
  returnTypeInferred = false,
  usedBy = 'formula-field',
  sample,
  layout = 'stacked',
  onCheck,
  required = false,
  disabled = false,
  testId = 'formula-editor',
}: Omit<FormulaEditorProps, 'usedBy'> & { readonly usedBy?: FormulaUsedBy | undefined }): ReactNode {
  const api = useApi();
  const t = useT();
  const id = useId();
  const { settings } = useBlocks();
  const { storageTypeOf } = useRenderers({ enabled: givenSchema === undefined });
  const expression = useRef<ExpressionHandle>(null);
  const generation = useRef(0);
  const running = useRef<AbortController | null>(null);
  /** The person changed the formula: from here on it checks itself. */
  const edited = useRef(false);
  const [used, setUsed] = useState(layout === 'side');
  const [entered, setEntered] = useState<readonly string[]>([]);
  const [picking, setPicking] = useState<'fields' | 'functions' | null>(null);

  // The collection's name and id: a caller gives one, and the other is read when it is needed.
  const byId = useRecord('collections', givenId ?? '', {
    enabled: used && givenName === undefined && givenId !== undefined,
    staleTime: 60_000,
  });
  const byName = useRecords(
    'collections',
    { filter: { name: { eq: givenName ?? '' } }, page: { number: 1, size: 1 } },
    { enabled: givenId === undefined && givenName !== undefined },
  );
  const collectionId = givenId ?? byName.data?.data?.[0]?.id;
  const readName: unknown = byId.data?.record?.attributes?.name;
  const root = givenName ?? (typeof readName === 'string' ? readName : DRAFT);
  const draft = useMemo<FieldSet>(() => draftFields(givenSchema), [givenSchema]);
  const definitions = useDefinitions(used || givenSchema === undefined ? [root, ...entered] : [], draft);
  const served = definitions.get(root)?.fields;
  const fieldSchema = useMemo<FormulaEnvironmentFieldSchema>(
    // The contract's schema does not name MONEY yet; the engine takes it (kn-dev spec p10/03 R16).
    () => givenSchema ?? (formulaSchema(served ?? [], storageTypeOf) as FormulaEnvironmentFieldSchema),
    [givenSchema, served, storageTypeOf],
  );
  const computedFields = useMemo(
    () =>
      givenComputed ??
      (givenSchema === undefined
        ? (served ?? []).filter((field) => field.computed === true).map((field) => field.name)
        : NO_COMPUTED),
    [givenComputed, givenSchema, served],
  );
  const hops = relatedHops(usedBy, settings[RELATED_DEPTH_SETTING]);
  const accept = useMemo<Accept>(() => ({ hops, linkPaths: true }), [hops]);
  const functions = useMemo(() => functionsFor(usedBy), [usedBy]);

  /** The caller's samples, and the sample record's values of the names the formula reads. */
  const samples = useMemo<Readonly<Record<string, JsonValue>>>(() => {
    if (sample === undefined || sample.collection !== root) return sampleValues;
    const values: Record<string, JsonValue> = {};
    for (const name of Object.keys(fieldSchema)) {
      const own = fieldValue(sample.record, name);
      if (own !== undefined && !computedFields.includes(name)) values[name] = own as JsonValue;
    }
    for (const path of relatedPaths(value.expression)) {
      const resolved = resolvePath(path, root, definitions);
      const related = resolved.state === 'known' ? sampleValue(sample, resolved.segments) : undefined;
      if (related !== undefined) values[path] = related as JsonValue;
    }
    return { ...values, ...sampleValues };
  }, [sample, root, sampleValues, fieldSchema, computedFields, value.expression, definitions]);

  const inputs = {
    api,
    collectionId,
    fieldId,
    expression: value.expression,
    returnType: value.returnType,
    fieldSchema,
    sampleValues: samples,
    computedFields,
    usedBy,
  };
  const [check, setCheck] = useState<FormulaCheck | null>(null);
  const [preview, setPreview] = useState<Preview | null>(null);
  const [busy, setBusy] = useState<'check' | 'preview' | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [previewUnavailable, setPreviewUnavailable] = useState(false);
  const checkable = collectionId !== undefined && !disabled && value.expression.trim() !== '';
  const report = useRef(onCheck);
  report.current = onCheck;
  const run = useRef<() => Promise<FormulaCheck | null>>(async () => null);

  /** Drops what the last text answered, and stops a check still running for it. */
  function reset(): void {
    generation.current += 1;
    running.current?.abort();
    running.current = null;
    setCheck(null);
    setPreview(null);
    setBusy(null);
    setError(null);
    setPreviewUnavailable(false);
  }

  // The samples are compared by content: a definition that arrives must not repeat a check.
  const sampleText = JSON.stringify(samples);
  // biome-ignore lint/correctness/useExhaustiveDependencies: the inputs a check answers for
  useEffect(() => {
    reset();
    report.current?.(null);
    const timer = edited.current && checkable ? setTimeout(() => void run.current(), CHECK_AFTER_MS) : undefined;
    return () => {
      clearTimeout(timer);
      generation.current += 1;
      running.current?.abort();
    };
  }, [
    api,
    collectionId,
    fieldId,
    value.expression,
    value.returnType,
    fieldSchema,
    sampleText,
    computedFields,
    usedBy,
    checkable,
  ]);

  function edit(next: FormulaDefinition) {
    edited.current = true;
    onChange(next);
  }

  async function ask(
    returnType: FormulaDefinition['returnType'],
    signal: AbortSignal,
    id: string,
  ): Promise<FormulaCheck> {
    const answer = await records(api, 'formula-checks').create(
      {
        attributes: {
          expression: inputs.expression,
          returnType,
          values: inputs.sampleValues,
          ...(usedBy === 'formula-field' ? {} : { usedBy }),
        },
        relationships: {
          collectionId: { type: 'collections', id },
          ...(fieldId === undefined ? {} : { fieldId: { type: 'fields', id: fieldId } }),
        },
      },
      { signal },
    );
    const resource = answer.data as FormulaCheckRequestResponse['data'];
    if (answer.status !== 201 || resource.type !== 'formula-checks' || !resource.id || !isCheck(resource.attributes)) {
      throw new Error('Invalid formula check resource');
    }
    return resource.attributes;
  }

  async function validate(): Promise<FormulaCheck | null> {
    if (!checkable || collectionId === undefined) return null;
    reset();
    const request = generation.current;
    const controller = new AbortController();
    running.current = controller;
    setBusy('check');
    try {
      let answer = await ask(inputs.returnType, controller.signal, collectionId);
      if (returnTypeInferred && onlyReturnType(answer)) {
        const inferred = answer.inferredType;
        answer =
          inferred === 'TEXT' || inferred === 'NUMBER' || inferred === 'BOOLEAN'
            ? await ask(inferred, controller.signal, collectionId)
            : { ...answer, valid: true, diagnostics: [] };
      }
      if (request !== generation.current) return null;
      setCheck(answer);
      report.current?.(answer);
      return answer;
    } catch (failure) {
      if (request === generation.current) setError(failure);
      return null;
    } finally {
      if (request === generation.current) setBusy(null);
    }
  }
  run.current = validate;

  async function evaluate() {
    if (!checkable || busy !== null) return;
    const checked = check ?? (await validate());
    if (!checked?.valid) return;
    const snapshot = inputs;
    const request = ++generation.current;
    setBusy('preview');
    setPreview(null);
    setPreviewUnavailable(false);
    let engine: FormulaEngine | undefined;
    try {
      // Core resolves computed dependencies from metadata and ignores forged sample outputs, and it
      // alone knows a related field's type. A scalar-only client context cannot reproduce either.
      if (
        checked.fieldRefs.some((name) => name.includes('.') || snapshot.computedFields.includes(name)) ||
        relatedPaths(snapshot.expression).length > 0
      ) {
        if (!checked.preview) throw new Error('Computed preview unavailable');
        setPreview(checked.preview);
        return;
      }
      const formula = await import('@kn/formula');
      if (request !== generation.current) return;
      engine = await formula.initializeFormula({ limits: checked.limits });
      if (request !== generation.current) return;
      if (
        engine.metadata.engineVersion !== checked.engineVersion ||
        engine.metadata.tzdbVersion !== checked.tzdbVersion
      ) {
        throw new Error('Formula metadata changed');
      }
      const program = engine.compile(snapshot.expression, snapshot.fieldSchema);
      let candidate: Preview;
      try {
        const result = engine.evaluate(program, snapshot.sampleValues, checked.environment);
        if (result !== null && !['string', 'number', 'boolean'].includes(typeof result)) {
          throw new Error('Formula preview must be scalar');
        }
        candidate = { value: result as Preview['value'] };
      } catch (failure) {
        if (failure instanceof formula.FormulaError && request === generation.current) {
          candidate = { value: null, error: failure.toJSON() };
        } else {
          throw failure;
        }
      } finally {
        program.dispose();
      }
      // Caller metadata can be stale or omit a computed classification. Never present a
      // local result that disagrees with Core's checked dependency graph and sample input.
      if (
        !checked.preview ||
        !Object.is(candidate.value, checked.preview.value) ||
        candidate.error?.code !== checked.preview.error?.code ||
        candidate.error?.message !== checked.preview.error?.message ||
        candidate.error?.position !== checked.preview.error?.position
      ) {
        throw new Error('Formula preview disagrees with authoritative check');
      }
      if (request === generation.current) setPreview(candidate);
    } catch {
      if (request === generation.current) setPreviewUnavailable(true);
    } finally {
      engine?.dispose();
      if (request === generation.current) setBusy(null);
    }
  }

  const picker = (autoFocus: boolean): ReactNode => (
    <FieldPicker
      collection={root}
      {...(root === DRAFT ? { fields: draft.fields } : {})}
      accept={accept}
      sample={sample}
      note={hops === 0 && root !== DRAFT ? t('blocks.fieldBinder.noPaths') : undefined}
      autoFocus={autoFocus}
      onPick={(path) => {
        setPicking(null);
        // The popover gives the focus back first; the text box then takes it.
        requestAnimationFrame(() => expression.current?.insert(path));
      }}
    />
  );

  const body = (
    <section data-testid={testId} className="flex min-w-0 flex-col gap-3" aria-busy={busy !== null}>
      <Field id={`${id}-expression`} label={t('blocks.formula.expression')} required={required}>
        {(aria) => (
          <ExpressionInput
            id={id}
            aria={aria}
            handle={expression}
            value={value.expression}
            onChange={(text) => edit({ ...value, expression: text })}
            problems={(check?.diagnostics ?? []).flatMap(({ position }) => position ?? [])}
            functions={functions}
            root={root}
            definitions={definitions}
            accept={accept}
            onUse={() => setUsed(true)}
            onNeeds={(names) => setEntered((before) => [...new Set([...before, ...names])])}
            disabled={disabled}
            invalid={check?.valid === false}
            describedBy={check?.diagnostics.length ? `${id}-diagnostics` : aria['aria-describedby']}
          />
        )}
      </Field>
      <div className="flex flex-wrap items-center gap-2">
        {layout === 'side' ? null : (
          <BinderPopover
            label={t('blocks.fieldBinder.insertField')}
            open={picking === 'fields'}
            onOpenChange={(next) => {
              setUsed(true);
              setPicking(next ? 'fields' : null);
            }}
            trigger={(toggle) => (
              <Button
                type="button"
                size="sm"
                variant="secondary"
                disabled={disabled}
                testId="formula-insert-field"
                onClick={toggle}
              >
                <Icon name="plus" />
                {t('blocks.fieldBinder.insertField')}
              </Button>
            )}
          >
            {picker(true)}
          </BinderPopover>
        )}
        <FunctionPicker
          functions={functions}
          open={picking === 'functions'}
          onOpenChange={(next) => setPicking(next ? 'functions' : null)}
          onPick={(entry) => {
            setPicking(null);
            requestAnimationFrame(() => expression.current?.insertFunction(entry));
          }}
          disabled={disabled}
        />
      </div>
      {returnTypeInferred ? null : (
        <Field id={`${id}-return`} label={t('blocks.formula.returnType')} required={required && !returnTypeFixed}>
          {(aria) => (
            <NativeSelect
              {...aria}
              testId="formula-return-type"
              value={value.returnType}
              disabled={disabled || returnTypeFixed || fieldId !== undefined}
              onChange={(event) =>
                edit({ ...value, returnType: event.target.value as FormulaDefinition['returnType'] })
              }
            >
              {(['TEXT', 'NUMBER', 'BOOLEAN'] as const).map((type) => (
                <option key={type} value={type}>
                  {t(`blocks.formula.type.${type}`)}
                </option>
              ))}
            </NativeSelect>
          )}
        </Field>
      )}
      {givenId === undefined && givenName === undefined ? (
        <p className="text-sm text-muted-fg">{t('blocks.formula.saveCollectionFirst')}</p>
      ) : null}
      {keepsValue(usedBy) && relatedPaths(value.expression).length > 0 ? (
        <p data-testid="formula-related-note" className="m-0 text-muted-fg text-sm">
          {t('blocks.fieldBinder.relatedKept')}
        </p>
      ) : null}
      <div>
        <Button
          type="button"
          size="sm"
          variant="secondary"
          disabled={!checkable || busy !== null || check?.valid === false}
          onClick={() => void evaluate()}
        >
          {t(busy === 'preview' ? 'blocks.formula.previewing' : 'blocks.formula.preview')}
        </Button>
      </div>
      {error !== null ? (
        <fieldset disabled={disabled || busy !== null} className="min-w-0">
          <BlockError error={error} onRetry={() => void validate()} what="collection" />
        </fieldset>
      ) : null}
      {busy === 'check' ? (
        <p className="m-0 text-muted-fg text-sm" aria-live="polite">
          {t('blocks.formula.checking')}
        </p>
      ) : null}
      {check ? (
        <div data-testid="formula-check-result" className="flex flex-col gap-2 text-sm" aria-live="polite">
          <p>{t(check.valid ? 'blocks.formula.valid' : 'blocks.formula.invalid')}</p>
          {check.diagnostics.length ? (
            <ul id={`${id}-diagnostics`} className="flex flex-col gap-1">
              {check.diagnostics.map((diagnostic, index) => (
                <li key={`${diagnostic.code}:${diagnostic.position ?? index}`}>
                  <button
                    type="button"
                    className="text-left text-danger underline-offset-2 hover:underline focus-visible:outline focus-visible:outline-ring"
                    onClick={() => expression.current?.select(diagnostic.position ?? 0)}
                  >
                    {diagnostic.message}
                    {diagnostic.position === undefined
                      ? null
                      : ` ${t('blocks.formula.position', { position: diagnostic.position + 1 })}`}
                  </button>
                </li>
              ))}
            </ul>
          ) : null}
          <p className="text-muted-fg">
            {t('blocks.formula.environment', { now: check.environment.now, tz: check.environment.tz })}
          </p>
        </div>
      ) : null}
      {preview ? (
        <div
          data-testid="formula-preview"
          className="rounded-md border border-border bg-surface px-3 py-2 text-sm"
          aria-live="polite"
        >
          <output className="font-mono">
            {preview.value === null ? t('blocks.formula.null') : String(preview.value)}
          </output>
          {preview.error ? <p className="text-danger">{preview.error.message}</p> : null}
        </div>
      ) : null}
      {previewUnavailable ? (
        <ErrorMessage title={t('blocks.formula.unavailable')} detail={t('blocks.formula.reload')} />
      ) : null}
    </section>
  );
  return layout === 'side' ? (
    <div className="grid min-w-0 gap-4 md:grid-cols-2">
      {picker(false)}
      {body}
    </div>
  ) : (
    body
  );
}

/** Every function the surface runs, with its call and one line of help (R18). */
function FunctionList({
  functions,
  onPick,
}: {
  readonly functions: readonly FormulaFunction[];
  readonly onPick: (entry: FormulaFunction) => void;
}): ReactNode {
  const t = useT();
  return (
    <ul
      data-testid="formula-functions"
      className="m-0 flex max-h-80 list-none flex-col overflow-auto p-0"
      onWheel={(event) => event.stopPropagation()}
      onTouchMove={(event) => event.stopPropagation()}
    >
      {functions.map((entry) => (
        <li key={entry.name}>
          <button
            type="button"
            data-testid={`formula-function-${entry.name}`}
            className="flex w-full flex-col rounded-sm px-2 py-1.5 text-start text-sm hover:bg-accent focus-visible:bg-accent"
            onClick={() => onPick(entry)}
          >
            <span className="font-mono">{signatureOf(entry)}</span>
            <span className="text-muted-fg text-xs">{t(entry.messageKey)}</span>
          </button>
        </li>
      ))}
    </ul>
  );
}
