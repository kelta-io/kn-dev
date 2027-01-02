// The Rules and Records tabs (kn-dev spec p6/17 R6, R22, R23): the refusals judged at review, over
// the form's own fields, and the records a signature creates as a named user.
import type { CollectionSchema, CollectionSchemaField } from '@kn/sdk';
import { collectionSchemaQuery, useApi } from '@kn/sdk/react';
import { useCollections } from '@kn/shell-api';
import { Button, Icon, Input, NativeSelect, useT } from '@kn/ui';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useCallback } from 'react';
import { ConditionEditor, operand, ProblemsAt, useEditor } from '../documents/editors.tsx';
import { type PathOption, PathSelect } from '../documents/fields.tsx';
import { Labeled } from '../documents/labels.tsx';
import { isObject, type Json, type JsonObject, type Path, pointerOf, within } from '../documents/model.ts';
import type { Problem } from '../documents/Preview.tsx';
import { RunAsInput } from '../flows/RunAsInput.tsx';
import { RemoveButton } from './controls.tsx';
import { objectsOf, SET_SOURCES, type SetSource, textOf, unfinishedWrites } from './model.ts';

/** The form's fields as a picker's choices. */
export const formFields = (item: JsonObject): readonly PathOption[] =>
  objectsOf(item.fields).map((field) => ({
    path: textOf(field.name),
    label: textOf(field.label) || textOf(field.name),
  }));

export function Rules({ item }: { readonly item: JsonObject }): ReactNode {
  const t = useT();
  const { update } = useEditor();
  const rules = objectsOf(item.rules);
  const fields = formFields(item);
  const add = () => {
    const names = new Set(rules.map((rule) => rule.name));
    let number = rules.length + 1;
    while (names.has(`rule-${number}`)) number += 1;
    const field = fields[0]?.path ?? '';
    update(
      ['rules'],
      [...rules, { name: `rule-${number}`, field, message: '', when: { path: field, op: 'isNotNull' } }],
    );
  };
  return (
    <div className="flex max-w-2xl flex-col gap-3" data-testid="form-editor-rules">
      <p className="text-muted-fg text-sm">{t('setup.forms.rulesHint')}</p>
      {rules.map((rule, index) => {
        const at: Path = ['rules', index];
        return (
          <div key={index} className="flex flex-col gap-2 rounded border border-border p-2">
            <div className="flex items-end gap-2">
              <div className="grow">
                <Labeled label={t('setup.forms.ruleName')}>
                  <Input
                    value={textOf(rule.name)}
                    maxLength={63}
                    onChange={(event) => update([...at, 'name'], event.target.value)}
                  />
                </Labeled>
              </div>
              <RemoveButton
                label={t('setup.documents.remove')}
                onClick={() =>
                  update(
                    ['rules'],
                    rules.filter((_, other) => other !== index),
                  )
                }
              />
            </div>
            <ConditionEditor path={[...at, 'when']} value={rule.when} options={fields} />
            <PathSelect
              label={t('setup.forms.ruleField')}
              value={textOf(rule.field)}
              options={fields}
              onChange={(next) => update([...at, 'field'], next)}
            />
            <Labeled label={t('setup.forms.ruleMessage')}>
              <Input
                value={textOf(rule.message)}
                maxLength={500}
                onChange={(event) => update([...at, 'message'], event.target.value)}
              />
            </Labeled>
            <ProblemsAt path={at} />
          </div>
        );
      })}
      <div>
        <Button variant="secondary" size="sm" disabled={rules.length >= 50} onClick={add} testId="form-editor-add-rule">
          <Icon name="plus" />
          {t('setup.forms.addRule')}
        </Button>
      </div>
      <ProblemsAt path={['rules']} exact />
    </div>
  );
}

/**
 * Says core's refusal of an unfinished write in the admin's words: which record, which field and what
 * is still to be chosen. Core stays the judge: a write it does not refuse gets no problem here.
 */
export function useWriteProblems(): (problems: readonly Problem[], item: JsonObject) => readonly Problem[] {
  const t = useT();
  const api = useApi();
  const queries = useQueryClient();
  return useCallback(
    (problems, item) => {
      let left = problems;
      const found: Problem[] = [];
      for (const { path, record, collection, field, missing } of unfinishedWrites(item)) {
        const others = left.filter((problem) => !within(problem.pointer, path));
        if (others.length === left.length) continue;
        left = others;
        // The Records tab read the schema to offer the fields, so it is in the cache.
        const schema = queries.getQueryData<CollectionSchema>(collectionSchemaQuery(api, collection).queryKey);
        const name = schema?.displayName ?? collection;
        const label = schema?.fields.find((entry) => entry.name === field)?.displayName ?? field ?? '';
        found.push({
          pointer: pointerOf(path),
          message: t(`setup.forms.unfinished.${missing}`, { number: record, collection: name, field: label }),
        });
      }
      return [...left, ...found];
    },
    [api, queries, t],
  );
}

const sourceOf = (source: Json | undefined): SetSource =>
  SET_SOURCES.find((kind) => isObject(source) && kind in source) ?? 'answer';

const blankSource = (kind: SetSource): JsonObject =>
  kind === 'signedAt' || kind === 'formDocument' ? { [kind]: true } : { [kind]: '' };

/** Text-like types keep a typed constant as text; any other reads a number or a boolean. */
const TEXT_TYPES = /STRING|TEXT|PICKLIST|EMAIL|PHONE|URL|DATE|TIME|LOOKUP|MASTER_DETAIL/;

const writable = (schema: CollectionSchema | undefined): readonly CollectionSchemaField[] =>
  (schema?.fields ?? []).filter(
    (field) => !field.systemMaintained && field.readOnly !== true && field.computed !== true,
  );

/** One record a signature creates: its collection, and what each field gets. */
function Write({
  write,
  at,
  answers,
  paths,
  collections,
  onRemove,
}: {
  readonly write: JsonObject;
  readonly at: Path;
  readonly answers: readonly PathOption[];
  readonly paths: readonly PathOption[];
  readonly collections: readonly PathOption[];
  readonly onRemove: () => void;
}): ReactNode {
  const t = useT();
  const api = useApi();
  const { update } = useEditor();
  const collection = textOf(write.collection);
  const schema = useQuery({ ...collectionSchemaQuery(api, collection), enabled: collection !== '' });
  const targets = writable(schema.data);
  const set = isObject(write.set) ? write.set : {};
  const label = (name: string) => targets.find((field) => field.name === name)?.displayName ?? name;
  return (
    <div className="flex flex-col gap-2 rounded border border-border p-2" data-testid="form-editor-write">
      <div className="flex items-end gap-2">
        <div className="grow">
          <PathSelect
            label={t('setup.forms.writeCollection')}
            value={collection}
            options={collections}
            // Another collection has other fields.
            onChange={(next) => update(at, { collection: next, set: {} })}
          />
        </div>
        <RemoveButton label={t('setup.documents.remove')} onClick={onRemove} />
      </div>
      {Object.entries(set).map(([name, source]) => {
        const kind = sourceOf(source);
        const value = isObject(source) ? source[kind] : undefined;
        const path: Path = [...at, 'set', name];
        const text = TEXT_TYPES.test(targets.find((field) => field.name === name)?.type ?? 'STRING');
        return (
          <fieldset key={name} className="flex flex-wrap items-end gap-2 border-border border-t pt-2">
            <legend className="font-medium text-sm">{label(name)}</legend>
            <Labeled label={t('setup.forms.source')}>
              <NativeSelect
                value={kind}
                onChange={(event) => update(path, blankSource(event.target.value as SetSource))}
              >
                {SET_SOURCES.map((option) => (
                  <option key={option} value={option}>
                    {t(`setup.forms.source.${option}`)}
                  </option>
                ))}
              </NativeSelect>
            </Labeled>
            {kind === 'answer' || kind === 'path' ? (
              <PathSelect
                label={t('setup.documents.field')}
                value={textOf(value)}
                options={kind === 'answer' ? answers : paths}
                onChange={(next) => update(path, { [kind]: next })}
              />
            ) : null}
            {kind === 'value' ? (
              <Labeled label={t('setup.documents.value')}>
                <Input
                  value={value === undefined || value === null ? '' : String(value)}
                  onChange={(event) => update(path, { value: text ? event.target.value : operand(event.target.value) })}
                />
              </Labeled>
            ) : null}
            <RemoveButton
              label={t('setup.forms.removeTarget', { name: label(name) })}
              onClick={() => update(path, undefined)}
            />
            <ProblemsAt path={path} />
          </fieldset>
        );
      })}
      {collection === '' ? null : (
        <PathSelect
          label={t('setup.forms.addTarget')}
          value=""
          options={targets
            .filter((field) => !Object.hasOwn(set, field.name))
            .map((field) => ({ path: field.name, label: field.displayName ?? field.name }))}
          onChange={(name) => {
            if (name !== '') update([...at, 'set', name], blankSource('answer'));
          }}
          testId="form-editor-add-target"
        />
      )}
      <ProblemsAt path={at} exact />
      <ProblemsAt path={[...at, 'collection']} />
      <ProblemsAt path={[...at, 'set']} exact />
    </div>
  );
}

export function Writes({
  item,
  paths,
  isEncrypted,
}: {
  readonly item: JsonObject;
  readonly paths: readonly PathOption[];
  readonly isEncrypted: (path: string) => boolean;
}): ReactNode {
  const t = useT();
  const { update } = useEditor();
  // `id` links the new record to the form's own; core refuses an encrypted path here (R23).
  const sources = [
    { path: 'id', label: t('setup.forms.recordItself') },
    ...paths.filter((option) => !isEncrypted(option.path)),
  ];
  const collections = useCollections('app');
  const writes = objectsOf(item.writes);
  const options = (collections.data ?? []).map((entry) => ({ path: entry.name, label: entry.displayName }));
  return (
    <div className="flex max-w-2xl flex-col gap-3" data-testid="form-editor-writes">
      <p className="text-muted-fg text-sm">{t('setup.forms.writesHint')}</p>
      <RunAsInput
        id="form-editor-run-as"
        value={textOf(item.runAs)}
        onChange={(next) => update(['runAs'], next === '' ? null : next)}
      />
      <ProblemsAt path={['runAs']} />
      {writes.map((write, index) => (
        <Write
          key={index}
          write={write}
          at={['writes', index]}
          answers={formFields(item)}
          paths={sources}
          collections={options}
          onRemove={() =>
            update(
              ['writes'],
              writes.filter((_, other) => other !== index),
            )
          }
        />
      ))}
      <div>
        <Button
          variant="secondary"
          size="sm"
          disabled={writes.length >= 10}
          onClick={() => update(['writes'], [...writes, { collection: '', set: {} }])}
          testId="form-editor-add-write"
        >
          <Icon name="plus" />
          {t('setup.forms.addWrite')}
        </Button>
      </div>
      <ProblemsAt path={['writes']} exact />
    </div>
  );
}
